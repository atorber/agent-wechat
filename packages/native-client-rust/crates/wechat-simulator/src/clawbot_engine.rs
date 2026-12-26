//! Synthetic WeChat ClawBot (`@weclaw`) chat in the simulator, seeded only on
//! request via [`Control::SeedClawbot`] so default worlds stay unchanged.
use super::*;

/// The synthetic ClawBot chat identity.
pub(crate) const CLAWBOT_PEER: &str = "sim_clawbot@weclaw";
const CLAWBOT_NICKNAME: &str = "ClawBot Helper";
const QUESTION_TEXT: &str = "Can you summarize the weekend trail checklist?";
const ANSWER_XML: &str = concat!(
    r#"<msg><appmsg appid="" sdkver="0"><title>"#,
    "Here is a short checklist: water, shell jacket, headlamp, and the ferry timetable for the return trip.",
    r#"</title><type>1</type></appmsg></msg>"#,
);

/// Whether `username` is the synthetic ClawBot peer.
pub(super) fn is_known(username: &str) -> bool {
    username == CLAWBOT_PEER
}

/// Seed the synthetic ClawBot contact record and a short exchange (outgoing
/// plain text and an incoming type-49/subtype-1 text reply).
pub(super) fn seed_clawbot(db: &mut Connection, account: &str) -> Result<Value> {
    super::super::seed(db, account)?;
    let tx = db.transaction()?;
    let now = super::super::clock(&tx)?;
    let contact = p::message(&[
        p::bytes(1, &p::bytes(1, CLAWBOT_PEER.as_bytes())),
        p::bytes(2, &p::bytes(1, CLAWBOT_NICKNAME.as_bytes())),
        p::uint(7, u64::from(u32::MAX)),
        p::uint(8, 0),
    ])?;
    super::super::append(
        &tx,
        account,
        &SyncCommand {
            id: 2,
            payload: contact,
        },
    )?;
    let self_user = super::super::own(account);
    let (question_sid, question_cmd) = super::super::store_message(
        &tx,
        account,
        1,
        &self_user,
        CLAWBOT_PEER,
        (QUESTION_TEXT.as_bytes(), ""),
        now.saturating_add(10),
    )?;
    super::super::append(&tx, account, &question_cmd)?;
    let (answer_sid, answer_cmd) = super::super::store_message(
        &tx,
        account,
        49,
        CLAWBOT_PEER,
        &self_user,
        (ANSWER_XML.as_bytes(), ""),
        now.saturating_add(25),
    )?;
    super::super::append(&tx, account, &answer_cmd)?;
    super::super::notify(&tx, account, 1)?;
    tx.commit()?;
    Ok(json!({
        "ok": true,
        "clawbot": CLAWBOT_PEER,
        "messages": [question_sid, answer_sid],
    }))
}

/// Handle `bypoplog` (CGI 12607) pin/mute changes for the synthetic ClawBot peer.
pub(super) fn oplog(fields: &[p::Field]) -> Result<Vec<u8>> {
    let change = p::decode(p::data(fields, 4)?)?;
    let chat = std::str::from_utf8(p::data(&change, 1)?)?;
    ensure!(is_known(chat), "unknown_synthetic_clawbot");
    p::message(&[p::bytes(1, &p::int32(1, 0))])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_synthetic_clawbot_chat_and_accepts_setting_oplog() {
        let dir = wechat_platform::private_tempdir("simulator-clawbot-").unwrap();
        let engine = super::super::super::Engine::open(&dir.path().join("sim.sqlite")).unwrap();
        let seeded = engine
            .control(Control::SeedClawbot {
                account: "acc".into(),
            })
            .unwrap();
        assert_eq!(seeded["ok"], true);
        assert_eq!(seeded["clawbot"], CLAWBOT_PEER);
        assert_eq!(seeded["messages"].as_array().unwrap().len(), 2);

        let change = p::message(&[p::bytes(1, CLAWBOT_PEER.as_bytes()), p::uint(2, 1)]).unwrap();
        let reply = oplog(&[p::Field {
            number: 4,
            value: p::Value::Bytes(change),
        }])
        .unwrap();
        assert_eq!(p::base_code(&p::decode(&reply).unwrap()).unwrap(), 0);
    }
}
