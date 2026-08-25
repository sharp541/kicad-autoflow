//! `KiCad` executable-plugin entry point.

use kicad_ipc_rs::KiCadClient;

mod drc_adapter;
mod ipc_adapter;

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

    let drc_report = drc_adapter::run_current_board_drc(&client).await?;
    println!("{drc_report}");
    println!("DRC ran on a temporary board copy; the open board was not saved or changed.");
    Ok(())
}
