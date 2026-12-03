//! Offline Android API used by the optional UniFFI spike.

use swu_core::status::CheckinStatus;

uniffi::setup_scaffolding!();

/// The caller chooses when and how a person supplies the local text reply.
#[uniffi::export(callback_interface)]
pub trait ManualTextBroker: Send + Sync {
    fn read_reply(&self, prompt: String) -> String;
}

#[uniffi::export]
pub fn offline_probe() -> String {
    CheckinStatus::NoTask.message().to_owned()
}

#[uniffi::export]
pub fn confirm_local_text(broker: Box<dyn ManualTextBroker>) -> bool {
    broker.read_reply("输入 OK 确认本地演示".to_owned()).trim() == "OK"
}
