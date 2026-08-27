//! `KiCad` executable-plugin entry point.

use kicad_ipc_rs::KiCadClient;

mod drc_adapter;
mod ipc_adapter;
mod route_adapter;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("KiCad Autoflow failed: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let client = KiCadClient::connect().await?;

    if !client.has_open_board().await? {
        eprintln!("KiCad Autoflow: open a board in PCB Editor and try again.");
        return Ok(());
    }

    let snapshot = ipc_adapter::read_board_snapshot(&client).await?;
    let report = snapshot.preflight();

    println!("{report}");
    println!();

    let routing_plan = kicad_autoflow::planner::plan_board_nets(&snapshot);
    println!("{routing_plan}");
    println!();

    let baseline = drc_adapter::run_current_board_drc(&client).await?;
    let apply_entrypoint = std::env::current_exe()
        .ok()
        .and_then(|path| {
            path.file_stem()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .is_some_and(|name| name.ends_with("-apply"));
    let wants_apply = apply_entrypoint || std::env::args().any(|argument| argument == "--apply");
    let wants_validation =
        wants_apply || std::env::args().any(|argument| argument == "--validate-routes");
    if wants_validation {
        let pad_point_misses = ipc_adapter::verify_planner_pad_points(&client, &snapshot).await?;
        println!(
            "Planner pad-point hit test: {} miss(es)",
            pad_point_misses.len()
        );
        for miss in pad_point_misses.iter().take(20) {
            println!("  {miss}");
        }
        let board_items = route_adapter::board_file_items(&snapshot, &routing_plan)?;
        let candidate =
            drc_adapter::run_current_board_drc_with_items(&client, &board_items.contents).await?;
        let comparison = baseline.compare_candidate(&candidate);
        println!("{comparison}");
        if !comparison.accepted() {
            for finding in baseline.new_active_findings(&candidate) {
                println!(
                    "  NEW {} [{}] {}",
                    finding.severity, finding.finding_type, finding.description
                );
                for item in &finding.items {
                    println!(
                        "    {} at ({:.4}, {:.4})",
                        item.description, item.position.x, item.position.y
                    );
                }
            }
            for finding in candidate
                .findings
                .iter()
                .filter(|finding| finding.finding_type == "track_dangling")
                .take(6)
            {
                for item in &finding.items {
                    println!(
                        "  DANGLING {} at ({:.6}, {:.6})",
                        item.description, item.position.x, item.position.y
                    );
                }
            }
            println!();
            println!("{candidate}");
        }
        println!("DRC ran on a routed temporary copy; the open board was not changed.");
        if wants_apply {
            if !comparison.accepted() {
                return Err("route candidate failed KiCad DRC acceptance".into());
            }
            let mut accepted_plan = routing_plan;
            accepted_plan.safe_to_apply = true;
            let created = route_adapter::apply_plan(&client, &snapshot, &accepted_plan).await?;
            println!("Applied {created} track segment(s) as one KiCad Undo step.");
            println!("The board was not saved automatically.");
        }
        return Ok(());
    }

    println!("{baseline}");
    println!("DRC ran on a temporary board copy; the open board was not saved or changed.");
    Ok(())
}
