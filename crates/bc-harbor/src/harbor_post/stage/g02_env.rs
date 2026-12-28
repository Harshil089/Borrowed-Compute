//! G-02 env: what kind of host the primitive runs on — container, pod, serverless
//! function, VM or bare metal — from the signals the host reports itself. Bounded reads,
//! seven commands; an absent signal never implies a class.

use crate::error::Result;
use crate::harbor_post::ephemeral;
use crate::harbor_post::frame;
use crate::harbor_post::pe::PeClass;
use crate::harbor_post::Session;

fn present(text: &str) -> Option<String> {
    let t = text.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

/// Runs the host-class stage.
pub async fn run(s: &mut Session) -> Result<()> {
    let uname = s.run_command("G-02", "uname", "uname -a", PeClass::Pe1).await?;
    let docker = s.run_command("G-02", "dockerenv", "test -f /.dockerenv && echo yes", PeClass::Pe1).await?;
    let cgroup = s.run_command("G-02", "cgroup", "head -5 /proc/self/cgroup", PeClass::Pe1).await?;
    let aws = s.run_command("G-02", "aws-env", "printenv AWS_EXECUTION_ENV", PeClass::Pe1).await?;
    let lambda = s.run_command("G-02", "lambda", "printenv AWS_LAMBDA_TASK_ROOT", PeClass::Pe1).await?;
    let kube = s.run_command("G-02", "kube", "printenv KUBERNETES_SERVICE_HOST", PeClass::Pe1).await?;
    let virt = s.run_command("G-02", "virt", "systemd-detect-virt", PeClass::Pe1).await?;

    let signals = ephemeral::Signals {
        dockerenv: docker.stdout.trim() == "yes",
        cgroup: cgroup.stdout.clone(),
        aws_execution_env: present(&aws.stdout),
        lambda_task_root: present(&lambda.stdout).is_some(),
        kube_token: false,
        kube_host: present(&kube.stdout),
        detect_virt: present(&virt.stdout),
    };
    s.ephemeral = ephemeral::classify(&signals);

    let proof = frame::execution_proof(&uname.stdout, "uname -a");
    if let Some(r) = s.records.iter_mut().find(|r| r.stage == "G-02" && r.name == "uname") {
        r.proof = Some(format!("{proof:?}"));
    }
    if let Some(r) = s.records.iter_mut().find(|r| r.stage == "G-02" && r.name == "virt") {
        r.detail = format!("host class: {} (persistence {})", s.ephemeral.as_str(), if ephemeral::persistence_worth_proposing(s.ephemeral) { "worth proposing" } else { "not proposed" });
    }
    Ok(())
}