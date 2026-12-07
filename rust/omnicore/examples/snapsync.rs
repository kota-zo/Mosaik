//! Verify the native login surface without contacting Snapchat or using credentials.
use std::sync::Arc;
struct Quiet;
impl omnicore::ChangeListener for Quiet {
    fn on_change(&self, _: String) {}
}
fn main() -> anyhow::Result<()> {
    let dir = std::env::args().nth(1).expect("data directory");
    let engine = omnicore::Engine::open(dir, Arc::new(Quiet))?;
    let login: serde_json::Value = serde_json::from_str(&engine.start_login("snapchat".into(), "session".into())?)?;
    assert_eq!(login["step"]["type"], "user_input");
    let session = login["session_id"].as_str().unwrap().to_owned();
    assert!(
        engine
            .submit_login(session.clone(), r#"{"cookies":"invalid"}"#.into())
            .is_err()
    );
    engine.cancel_login(session);
    println!("Native session form verified; invalid credentials rejected.");
    Ok(())
}
