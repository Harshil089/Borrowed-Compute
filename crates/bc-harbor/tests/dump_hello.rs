#[test]
fn dump_hello() {
    let spec = bc_harbor::transport::tls::ClientHelloSpec::modern("example.com");
    let hello = spec.build();
    let hex: Vec<String> = hello.iter().map(|b| format!("{b:02x}")).collect();
    eprintln!("{}", hex.join(" "));
}
