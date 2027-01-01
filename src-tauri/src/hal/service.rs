//! The service compiles only the fixed board protocol. No desktop configuration,
//! declarative manifest loader, generic EC bridge, extensions or driver installation.
pub mod vault {
    pub mod p916f_pmc2;
    pub mod xingyao;
}
pub mod declarative {
    pub mod wmi_mailbox;
}
pub mod p916f_charge;
mod stx_native;
pub mod xingyao_protocol;
use openrevo_hardware::{Action, Reply, Snapshot};
use p916f_charge::{verify_identity, NativeChargeSnapshot};
use stx_native as native;
use winreg::{enums::HKEY_LOCAL_MACHINE, RegKey};

fn supported(maker: &str, board: &str, bios: &str) -> bool {
    maker == "MECHREVO"
        && board == "XINGYAO Series-P916F-STX"
        && bios == vault::p916f_pmc2::BIOS_VERSION
}

// Reuse the service's exact hardware identity gate; no broadened privileges.
pub fn mimo_board_supported() -> bool {
    let Ok(key) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(r"HARDWARE\DESCRIPTION\System\BIOS") else { return false; };
    let field = |name: &str| key.get_value::<String, _>(name).unwrap_or_default();
    supported(&field("BaseBoardManufacturer"), &field("BaseBoardProduct"), &field("BIOSVersion"))
}

fn guard<T: PartialEq>(current: T, expected: T) -> Result<(), String> {
    if current != expected {
        return Err("硬件状态已变化，请刷新后重试".into());
    }
    Ok(())
}

pub fn execute(action: Action) -> Reply {
    let action = action.validate()?;
    let key = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"HARDWARE\DESCRIPTION\System\BIOS")
        .map_err(|_| "无法读取主板信息")?;
    let field = |name: &str| key.get_value::<String, _>(name).unwrap_or_default();
    let bios = field("BIOSVersion");
    if !supported(
        &field("BaseBoardManufacturer"),
        &field("BaseBoardProduct"),
        &bios,
    ) {
        return Err("此服务只支持 MECHREVO P916F-STX、BIOS 1.15。当前设备未启用固件操作。".into());
    }
    let gate = verify_identity(Some(vault::xingyao::MODEL_ID), &bios);
    match action {
        Action::Status {} | Action::Telemetry {} | Action::ChargeStatus {} => {}
        Action::MimoStatus {} | Action::MimoOptIn { .. } | Action::MimoRetryRestore {} => return Err("MIMO 命令仅由网络策略服务处理".into()),
        Action::Mode { expected, value } => {
            guard(native::read_mode()?, expected)?;
            if value != expected {
                native::set_mode(value)?
            }
        }
        Action::Timer { expected, seconds } => {
            guard(native::read_timer()?, u32::from(expected))?;
            if seconds != expected {
                native::set_timer(u32::from(seconds))?
            }
        }
        Action::Charge {
            enabled,
            first,
            second,
            limit,
        } => {
            let outcome = p916f_charge::apply_policy(
                &gate,
                limit != 100,
                limit,
                NativeChargeSnapshot {
                    enabled,
                    threshold1: first,
                    threshold2: second,
                },
            )?;
            if !outcome.applied {
                return Err(format!(
                    "充电策略未确认：{} {}",
                    outcome.failed.unwrap_or_default(),
                    outcome.rollback.unwrap_or_default()
                ));
            }
        }
    }
    let mut result = Snapshot::default();
    if matches!(action, Action::ChargeStatus {}) {
        let c = p916f_charge::query_state(&gate);
        if let (true, Some(on), Some(a), Some(b)) = (c.available, c.enabled, c.threshold1, c.threshold2) {
            result.charge = Some((on, a, b));
        } else {
            result.warnings.push(format!("充电上限：{}", c.reason.unwrap_or_default()));
        }
        return Ok(result);
    }
    let mut warn = |label: &str, detail: String| result.warnings.push(format!("{label}：{detail}"));
    match native::read_mode() {
        Ok(v) => result.mode = Some(v),
        Err(e) => warn("模式", e),
    }
    match native::read_timer() {
        Ok(v) => result.timer = Some(v as u16),
        Err(e) => warn("背光", e),
    }
    match native::read_fans() {
        Ok(v) => result.fans = Some(v),
        Err(e) => warn("风扇", e),
    }
    if matches!(action, Action::Telemetry {}) {
        return Ok(result);
    }
    let c = p916f_charge::query_state(&gate);
    if let (true, Some(on), Some(a), Some(b)) = (c.available, c.enabled, c.threshold1, c.threshold2)
    {
        result.charge = Some((on, a, b));
    } else {
        warn("充电上限", c.reason.unwrap_or_default())
    }
    confirm(action, result)
}

fn confirm(action: Action, s: Snapshot) -> Reply {
    let verified = match action {
        Action::Status {} | Action::Telemetry {} | Action::ChargeStatus {} => true,
        Action::MimoStatus {} | Action::MimoOptIn { .. } | Action::MimoRetryRestore {} => false,
        Action::Mode { value, .. } => s.mode == Some(value),
        Action::Timer { seconds, .. } => s.timer == Some(seconds),
        Action::Charge { limit: 100, .. } => matches!(s.charge, Some((0, _, _))),
        Action::Charge { limit, .. } => s.charge == Some((1, limit, 100)),
    };
    if verified {
        Ok(s)
    } else {
        Err("最终读数不符或不可用，请刷新核对，未自动重试写入。".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_board_only() {
        assert!(supported("MECHREVO", "XINGYAO Series-P916F-STX", "1.15"));
        assert!(!supported("MECHREVO", "XINGYAO Series-P916F-PTL", "1.15"));
        assert!(!supported("MECHREVO", "XINGYAO Series-P916F-STX", "1.16"));
        assert!(!supported("", "XINGYAO Series-P916F-STX", "1.15"));
    }
    #[test]
    fn stale_or_unconfirmed_is_not_success() {
        assert!(guard(2, 3).is_err());
        assert!(confirm(
            Action::Mode {
                expected: 2,
                value: 3
            },
            Snapshot::default()
        )
        .is_err());
        let a = Action::Charge {
            enabled: 0,
            first: 0,
            second: 0,
            limit: 80,
        };
        assert!(confirm(
            a,
            Snapshot {
                charge: Some((1, 80, 90)),
                ..Default::default()
            }
        )
        .is_err());
        assert!(confirm(
            a,
            Snapshot {
                charge: Some((1, 80, 100)),
                ..Default::default()
            }
        )
        .is_ok());
    }
}
