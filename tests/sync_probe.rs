use seedark_rs::rpc::Manager;
fn assert_send<T: Send>() {}
fn assert_sync<T: Sync>() {}
#[test]
fn manager_sync() {
    assert_send::<Manager>();
    assert_sync::<Manager>();
    assert_send::<seedark_rs::rpc::Credentials>();
    assert_send::<seedark_rs::models::Torrent>();
}
