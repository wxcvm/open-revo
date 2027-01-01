// Pure policy, independent of Windows and hardware; also runnable with rustc --test.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Power {
    Ac,
    Battery,
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
#[cfg_attr(windows, derive(serde::Serialize, serde::Deserialize))]
pub struct Reading {
    pub id: String,
    pub driver: String,
    pub value: String,
    pub no_smps: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
#[cfg_attr(windows, derive(serde::Serialize, serde::Deserialize))]
pub struct Lease {
    pub before: Reading,
    pub uncertain: bool,
    pub restore_attempted: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Decision {
    Idle,
    Hold,
    Apply,
    Restore,
    Release,
    Conflict,
}

pub fn plan(enabled: bool, power: Power, lease: Option<&Lease>, live: &Reading) -> Decision {
    if enabled && power == Power::Unknown {
        return Decision::Hold;
    }
    let want_ac = enabled && power == Power::Ac;
    match lease {
        None if want_ac && live.value != live.no_smps => Decision::Apply,
        None => Decision::Idle,
        Some(l)
            if l.before.id != live.id
                || l.before.driver != live.driver
                || l.before.no_smps != live.no_smps =>
        {
            Decision::Conflict
        }
        Some(_) if live.value != live.no_smps => {
            // External edit or failed write. Never overwrite a different value.
            // Keep ownership record on AC to prevent reasserting on next resume.
            if !want_ac {
                Decision::Release
            } else {
                Decision::Conflict
            }
        }
        Some(l) if !want_ac && l.restore_attempted => Decision::Hold,
        Some(_) if !want_ac => Decision::Restore,
        Some(l) if l.uncertain => Decision::Hold,
        Some(_) => Decision::Idle,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn reading(value: &str) -> Reading {
        Reading {
            id: "a".into(),
            driver: "24.90.0.3".into(),
            value: value.into(),
            no_smps: "3".into(),
        }
    }
    fn lease() -> Lease {
        Lease {
            before: reading("2"),
            uncertain: false,
            restore_attempted: false,
        }
    }
    #[test]
    fn opt_in_only_ac() {
        assert_eq!(plan(false, Power::Ac, None, &reading("2")), Decision::Idle);
        assert_eq!(
            plan(true, Power::Battery, None, &reading("2")),
            Decision::Idle
        );
        assert_eq!(
            plan(true, Power::Unknown, None, &reading("2")),
            Decision::Hold
        );
        assert_eq!(plan(true, Power::Ac, None, &reading("2")), Decision::Apply);
    }
    #[test]
    fn existing_no_smps_not_owned() {
        assert_eq!(plan(true, Power::Ac, None, &reading("3")), Decision::Idle);
        assert_eq!(
            plan(true, Power::Battery, None, &reading("3")),
            Decision::Idle
        );
    }
    #[test]
    fn restore_original_and_idempotence() {
        let l = lease();
        assert_eq!(
            plan(true, Power::Ac, Some(&l), &reading("3")),
            Decision::Idle
        );
        assert_eq!(
            plan(true, Power::Battery, Some(&l), &reading("3")),
            Decision::Restore
        );
        assert_eq!(
            plan(false, Power::Unknown, Some(&l), &reading("3")),
            Decision::Restore
        );
        assert_eq!(
            plan(false, Power::Ac, Some(&l), &reading("2")),
            Decision::Release
        );
        assert_eq!(
            plan(false, Power::Battery, None, &reading("2")),
            Decision::Idle
        );
    }
    #[test]
    fn external_edit_never_overwritten() {
        let l = lease();
        assert_eq!(
            plan(true, Power::Ac, Some(&l), &reading("0")),
            Decision::Conflict
        );
        assert_eq!(
            plan(true, Power::Battery, Some(&l), &reading("1")),
            Decision::Release
        );
        assert_eq!(
            plan(true, Power::Ac, Some(&l), &reading("2")),
            Decision::Conflict
        );
    }
    #[test]
    fn stale_driver_or_adapter_never_written() {
        let l = lease();
        let mut r = reading("3");
        r.id = "b".into();
        assert_eq!(
            plan(false, Power::Battery, Some(&l), &r),
            Decision::Conflict
        );
        r.id = "a".into();
        r.driver = "24.99".into();
        assert_eq!(
            plan(false, Power::Battery, Some(&l), &r),
            Decision::Conflict
        );
    }
    #[test]
    fn unknown_and_interrupted_apply_never_repeated() {
        let mut l = lease();
        l.uncertain = true;
        assert_eq!(
            plan(true, Power::Ac, Some(&l), &reading("3")),
            Decision::Hold
        );
        assert_eq!(
            plan(true, Power::Ac, Some(&l), &reading("2")),
            Decision::Conflict
        );
        assert_eq!(
            plan(true, Power::Unknown, Some(&l), &reading("3")),
            Decision::Hold
        );
        assert_eq!(
            plan(false, Power::Ac, Some(&l), &reading("3")),
            Decision::Restore
        );
        l.restore_attempted = true;
        assert_eq!(
            plan(false, Power::Ac, Some(&l), &reading("3")),
            Decision::Hold
        );
    }
}
