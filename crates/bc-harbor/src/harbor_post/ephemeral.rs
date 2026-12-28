//! Ephemeral-host classification (HARBOR POST PART 6 §6.1): what kind of host the
//! primitive runs on — container, pod, serverless function, VM or bare metal — decided
//! from signals the host itself reports. The classification drives two decisions:
//! whether a persistence plan is worth proposing (only VM and bare metal persist), and
//! how loudly the cleanup manifest says "this host may be gone by the next request".
//!
//! Conservative choice, recorded: signals are read in priority order (serverless, pod,
//! container, VM, bare) and the first match wins; an absent signal never implies a class.

use serde::{Deserialize, Serialize};

/// The host class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ephemeral {
    /// A container (Docker, containerd, …).
    Container,
    /// A Kubernetes pod.
    Pod,
    /// A serverless function (Lambda and friends).
    Serverless,
    /// A virtual machine.
    Vm,
    /// Bare metal, or a host that refused to say.
    Bare,
}

impl Ephemeral {
    /// Every class, in classification order.
    pub const ALL: [Ephemeral; 5] = [Ephemeral::Serverless, Ephemeral::Pod, Ephemeral::Container, Ephemeral::Vm, Ephemeral::Bare];

    /// True when the host persists across requests: only VM and bare metal do.
    #[must_use]
    pub fn persistent(&self) -> bool {
        matches!(self, Self::Vm | Self::Bare)
    }

    /// The class name.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Container => "container",
            Self::Pod => "pod",
            Self::Serverless => "serverless",
            Self::Vm => "vm",
            Self::Bare => "bare",
        }
    }
}

/// The signals the classification reads, gathered by stage G-02/G-08 from the host.
#[derive(Debug, Clone, Default)]
pub struct Signals {
    /// The `/.dockerenv` probe: the file exists.
    pub dockerenv: bool,
    /// The cgroup line from `/proc/1/cgroup` or `cat /proc/self/cgroup`.
    pub cgroup: String,
    /// The `AWS_EXECUTION_ENV` value, if set.
    pub aws_execution_env: Option<String>,
    /// The Lambda task root, if present.
    pub lambda_task_root: bool,
    /// The Kubernetes service-account token, if present.
    pub kube_token: bool,
    /// The `KUBERNETES_SERVICE_HOST` value, if set.
    pub kube_host: Option<String>,
    /// The `systemd-detect-virt` output, if the binary answered.
    pub detect_virt: Option<String>,
}

/// Classifies the host from its own signals, priority order: serverless, pod,
/// container, VM, bare.
#[must_use]
pub fn classify(s: &Signals) -> Ephemeral {
    // Serverless: Lambda-style execution environment.
    if s.lambda_task_root || s.aws_execution_env.as_deref().is_some_and(|v| v.contains("AWS_Lambda")) {
        return Ephemeral::Serverless;
    }
    // Pod: Kubernetes signals, or a kubepods cgroup.
    if s.kube_host.is_some() || s.kube_token || s.cgroup.contains("kubepods") {
        return Ephemeral::Pod;
    }
    // Container: Docker's marker file or a docker/containerd cgroup.
    if s.dockerenv || s.cgroup.contains("docker") || s.cgroup.contains("containerd") {
        return Ephemeral::Container;
    }
    // VM: systemd-detect-virt naming a hypervisor.
    if let Some(v) = s.detect_virt.as_deref() {
        if matches!(v, "kvm" | "vmware" | "virtualbox" | "xen" | "hyper-v" | "qemu" | "bochs" | "oracle") {
            return Ephemeral::Vm;
        }
    }
    Ephemeral::Bare
}

/// True when a persistence plan is worth proposing for `class`: only VM and bare metal.
#[must_use]
pub fn persistence_worth_proposing(class: Ephemeral) -> bool {
    class.persistent()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification_priority() {
        let mut s = Signals::default();
        assert_eq!(classify(&s), Ephemeral::Bare);
        s.aws_execution_env = Some("AWS_Lambda_nodejs20.x".into());
        assert_eq!(classify(&s), Ephemeral::Serverless);
        s.dockerenv = true; // serverless outranks container.
        assert_eq!(classify(&s), Ephemeral::Serverless);
        s.aws_execution_env = None;
        s.kube_token = true;
        assert_eq!(classify(&s), Ephemeral::Pod);
        s.kube_token = false;
        s.cgroup = "0::/docker/abc".into();
        assert_eq!(classify(&s), Ephemeral::Container);
        s.cgroup = "0::/kubepods/pod123".into();
        assert_eq!(classify(&s), Ephemeral::Pod);
        s.cgroup = String::new();
        s.dockerenv = false; // clear the container marker: the VM signal must decide.
        s.detect_virt = Some("kvm".into());
        assert_eq!(classify(&s), Ephemeral::Vm);
        s.detect_virt = Some("none".into());
        assert_eq!(classify(&s), Ephemeral::Bare);
    }

    #[test]
    fn persistence_only_vm_and_bare() {
        assert!(persistence_worth_proposing(Ephemeral::Vm));
        assert!(persistence_worth_proposing(Ephemeral::Bare));
        assert!(!persistence_worth_proposing(Ephemeral::Container));
        assert!(!persistence_worth_proposing(Ephemeral::Pod));
        assert!(!persistence_worth_proposing(Ephemeral::Serverless));
    }
}