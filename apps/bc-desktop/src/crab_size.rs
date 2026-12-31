//! What fits computers the person describes to Hermit (`ui/crab-talk.js`), which are not
//! paired and so were never measured.

use bc_cli::mesh::Fit;

/// Every model on the planner's list, against computers with `free_gb` of memory free.
#[tauri::command]
pub async fn crab_size(free_gb: Vec<f64>) -> Vec<Fit> {
    bc_cli::mesh::fits(&free_gb)
}
