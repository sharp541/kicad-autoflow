//! `KiCad` executable-plugin entry point.

use kicad_autoflow::summary::BoardSummary;
use kicad_ipc_rs::KiCadClient;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("KiCad Autoflow failed: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), kicad_ipc_rs::KiCadError> {
    let client = KiCadClient::connect().await?;

    if !client.has_open_board().await? {
        eprintln!("KiCad Autoflow: open a board in PCB Editor and try again.");
        return Ok(());
    }

    let nets = client.get_nets().await?;
    let item_buckets = client.get_all_pcb_items_raw().await?;
    let buckets = item_buckets.iter().map(|(object_type, items)| {
        let name = KiCadClient::pcb_object_type_name(object_type.code).unwrap_or("UNKNOWN");
        (name, items.len())
    });
    let summary = BoardSummary::from_type_buckets(nets.len(), buckets);

    println!("{summary}");
    Ok(())
}
