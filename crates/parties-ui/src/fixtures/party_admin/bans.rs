//! Who is banned from Night Shift.

use crate::model::Ban;
use crate::msg;

pub(super) fn bans() -> Vec<Ban> {
    let ban = |id, name: Option<&str>, fingerprint: &str, reason: &str, by: &str| Ban {
        id,
        name: name.map(str::to_owned),
        fingerprint: fingerprint.to_owned(),
        reason: reason.to_owned(),
        by: by.to_owned(),
    };
    vec![
        ban(
            3,
            None,
            "5C:21:9F:D0:3B:77:A1:64",
            "10 failed logins in one minute",
            &msg::ban_by_when(msg::audit_server(), &msg::date(9, 11, 2026)),
        ),
        ban(
            2,
            Some("Rook"),
            "9D:4E:02:AA:7C:15:E8:30",
            "Spam links in #general",
            &msg::ban_by_when("IceTroll", &msg::date(6, 11, 2026)),
        ),
        ban(
            1,
            Some("vex_"),
            "E2:60:1B:C9:58:0D:F4:12",
            &msg::ban_reason_until("Harassment in voice", &msg::date(21, 11, 2026)),
            &msg::ban_by_when("Sara", &msg::date(21, 10, 2026)),
        ),
    ]
}
