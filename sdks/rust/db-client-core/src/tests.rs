use crate::tls::host_from_addr;

#[test]
fn host_from_addr_handles_ipv4_and_ipv6() {
    assert_eq!(host_from_addr("127.0.0.1:4400"), "127.0.0.1");
    assert_eq!(host_from_addr("[::1]:4400"), "::1");
    assert_eq!(host_from_addr("localhost:4400"), "localhost");
}
