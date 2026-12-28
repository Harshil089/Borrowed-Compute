//! The twelve stages (HARBOR POST PART 5): each stage runs one bounded probe group and
//! records what it proved. Stages are dispatched by id; a climb runs a prefix of
//! [`STAGE_ORDER`] (the rung ladder in [`PostRung`](crate::harbor_post::PostRung)).

pub mod g01_identity;
pub mod g02_env;
pub mod g03_files;
pub mod g04_processes;
pub mod g05_net;
pub mod g06_secrets;
pub mod g07_users;
pub mod g08_runtime;
pub mod g09_pivot;
pub mod g10_exfil;
pub mod g11_cleanup;
pub mod g12_impact;

use crate::error::{Error, Result};
use crate::harbor_post::Session;

/// The stage ids, in ladder order.
pub const STAGE_ORDER: [&str; 12] = ["G-01", "G-02", "G-03", "G-04", "G-05", "G-06", "G-07", "G-08", "G-09", "G-10", "G-11", "G-12"];

/// Runs one stage by id. An unknown id is a data error, never a silent skip.
pub async fn run(s: &mut Session, stage: &str) -> Result<()> {
    match stage {
        "G-01" => g01_identity::run(s).await,
        "G-02" => g02_env::run(s).await,
        "G-03" => g03_files::run(s).await,
        "G-04" => g04_processes::run(s).await,
        "G-05" => g05_net::run(s).await,
        "G-06" => g06_secrets::run(s).await,
        "G-07" => g07_users::run(s).await,
        "G-08" => g08_runtime::run(s).await,
        "G-09" => g09_pivot::run(s).await,
        "G-10" => g10_exfil::run(s).await,
        "G-11" => g11_cleanup::run(s).await,
        "G-12" => g12_impact::run(s).await,
        other => Err(Error::data("stage", format!("unknown stage `{other}`"))),
    }
}

/// Runs the first `n` stages of [`STAGE_ORDER`], in order.
pub async fn run_all(s: &mut Session, n: usize) -> Result<()> {
    for stage in STAGE_ORDER.iter().take(n) {
        run(s, stage).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_order_is_ordered() {
        assert_eq!(STAGE_ORDER.len(), 12);
        assert_eq!(STAGE_ORDER[0], "G-01");
        assert_eq!(STAGE_ORDER[11], "G-12");
    }
}