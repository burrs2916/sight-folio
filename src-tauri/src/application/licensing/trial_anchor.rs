//! 试用起点锚点（仅 Windows）。
//!
//! 防止「卸载 → 重装 → 试用期清零重来」的无限试用漏洞：
//! MSIX 卸载会清空 `%LOCALAPPDATA%\Packages\<family>\LocalState`（license.json 所在），
//! 但 `%PUBLIC%` 是 MSIX 明确允许写入、且卸载不清空的目录。
//! 把 `trial_started_at` 同时备份一份到 `%PUBLIC%\SightFolio\trial-anchor.json`，
//! 重装后 license.json 丢起点时按锚点继续计时。
//!
//! 安全口径：防君子不防小人（手动删锚点文件可绕过）；强对抗需要服务端签名校验，现阶段不做。
//! 锚点只管试用起点；Pro 恢复靠 Store entitlement 同步（只加不减），不进锚点。

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

const ANCHOR_DIR_NAME: &str = "SightFolio";
const ANCHOR_FILE_NAME: &str = "trial-anchor.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TrialAnchorState {
    trial_started_at: String,
}

/// `%PUBLIC%`（MSIX 可写且卸载不清空）；环境变量缺失时回落到默认路径。
fn anchor_base_dir() -> PathBuf {
    std::env::var("PUBLIC")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("C:\\Users\\Public"))
}

fn anchor_path_in(base: &PathBuf) -> PathBuf {
    base.join(ANCHOR_DIR_NAME).join(ANCHOR_FILE_NAME)
}

/// 读锚点起点。文件不存在返回 `Ok(None)`；存在但损坏返回 Err（调用方记日志后忽略）。
fn read_started_at_in(path: &PathBuf) -> Result<Option<String>, String> {
    let content = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("读取试用锚点失败: {}", e)),
    };
    let anchor: TrialAnchorState =
        serde_json::from_str(&content).map_err(|e| format!("解析试用锚点失败: {}", e))?;
    Ok(Some(anchor.trial_started_at))
}

/// 原子写锚点：先写 tmp 再 rename，与 license.json 同一口径。
fn write_anchor_in(path: &PathBuf, started_at: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建锚点目录失败: {}", e))?;
    }
    let json = serde_json::to_string_pretty(&TrialAnchorState {
        trial_started_at: started_at.to_string(),
    })
    .map_err(|e| format!("序列化试用锚点失败: {}", e))?;
    let tmp_path = path.with_extension("json.tmp");
    fs::write(&tmp_path, &json).map_err(|e| format!("写入试用锚点(tmp)失败: {}", e))?;
    fs::rename(&tmp_path, path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!("rename 试用锚点失败: {}", e)
    })?;
    Ok(())
}

/// 读真实锚点（`%PUBLIC%\SightFolio\trial-anchor.json`）。
pub fn read_started_at() -> Result<Option<String>, String> {
    read_started_at_in(&anchor_path_in(&anchor_base_dir()))
}

/// 锚点缺失时补写；已存在则不动（锚点只在 license.json 丢起点时作为恢复源）。
pub fn ensure_anchor(started_at: &str) {
    let path = anchor_path_in(&anchor_base_dir());
    match read_started_at_in(&path) {
        Ok(None) => {
            if let Err(e) = write_anchor_in(&path, started_at) {
                eprintln!("[licensing] 补写试用锚点失败：{}", e);
            }
        }
        Ok(Some(_)) => {}
        Err(e) => eprintln!("[licensing] 检查试用锚点失败：{}", e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_base(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "sight_folio_anchor_test_{}_{}",
            tag,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn write_then_read_roundtrip() {
        let base = temp_base("roundtrip");
        let path = anchor_path_in(&base);
        assert_eq!(read_started_at_in(&path).unwrap(), None);

        write_anchor_in(&path, "2026-12-01T00:00:00Z").unwrap();
        assert_eq!(
            read_started_at_in(&path).unwrap().as_deref(),
            Some("2026-12-01T00:00:00Z")
        );

        // 覆盖写也走同一函数（tmp + rename）。
        write_anchor_in(&path, "2026-12-02T00:00:00Z").unwrap();
        assert_eq!(
            read_started_at_in(&path).unwrap().as_deref(),
            Some("2026-12-02T00:00:00Z")
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn corrupt_anchor_is_err_not_none() {
        let base = temp_base("corrupt");
        let path = anchor_path_in(&base);
        fs::create_dir_all(&path.parent().unwrap()).unwrap();
        fs::write(&path, "not json").unwrap();
        assert!(read_started_at_in(&path).is_err());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn missing_anchor_is_none_not_err() {
        let base = temp_base("missing");
        let path = anchor_path_in(&base);
        assert!(matches!(read_started_at_in(&path), Ok(None)));
        let _ = fs::remove_dir_all(&base);
    }
}
