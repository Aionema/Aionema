//! Prefer a concrete released MaiBot host/SDK pair. Older v2 plugins may
//! use a strictly SDK-only profile. The native SDK remains independent.
use serde::{Deserialize, Serialize};
use serde_json::Value;

type Version = [u32; 3];

const HOST_RANGE: &str = "清单需要有效的 MaiBot 宿主版本上下限。";
const SDK_RANGE: &str = "清单需要有效的 MaiBot SDK 版本上下限。";
const HOST_UNAVAILABLE: &str = "宿主版本范围未覆盖已接入的 MaiBot 1.3 或 1.4 版本。";
const SDK_UNAVAILABLE: &str = "找不到同时满足宿主和插件要求的 MaiBot SDK 版本。";

// Lower bounds in the tagged pyproject.toml files. These are inclusive
// patch ranges, not wildcard matches for future releases.
const SERIES: &[(u32, u32, u32, Version)] = &[
    (4, 11, 11, [2, 24, 0]),
    (4, 4, 10, [2, 23, 0]),
    (4, 3, 3, [2, 22, 1]),
    (4, 0, 2, [2, 20, 0]),
    (3, 19, 19, [2, 20, 0]),
    (3, 17, 18, [2, 19, 0]),
    (3, 13, 16, [2, 16, 0]),
    (3, 6, 12, [2, 12, 0]),
    (3, 5, 5, [2, 10, 0]),
    (3, 2, 4, [2, 9, 0]),
    (3, 0, 1, [2, 8, 2]),
];
const SDKS: &[Version] = &[
    [2, 0, 0],
    [2, 1, 0],
    [2, 2, 0],
    [2, 3, 0],
    [2, 4, 0],
    [2, 5, 0],
    [2, 5, 1],
    [2, 5, 2],
    [2, 5, 3],
    [2, 6, 0],
    [2, 7, 0],
    [2, 7, 1],
    [2, 8, 0],
    [2, 8, 1],
    [2, 8, 2],
    [2, 9, 0],
    [2, 10, 0],
    [2, 11, 0],
    [2, 12, 0],
    [2, 13, 0],
    [2, 14, 0],
    [2, 15, 0],
    [2, 16, 0],
    [2, 17, 0],
    [2, 19, 0],
    [2, 20, 0],
    [2, 21, 0],
    [2, 22, 0],
    [2, 22, 1],
    [2, 23, 0],
    [2, 24, 0],
];

fn parse(value: &str) -> Option<Version> {
    let mut fields = value.split('.');
    let mut parts = [0; 3];
    for part in &mut parts {
        let field = fields.next()?;
        if field.is_empty()
            || (field.len() > 1 && field.starts_with('0'))
            || !field.bytes().all(|c| c.is_ascii_digit())
        {
            return None;
        }
        *part = field.parse().ok()?;
    }
    fields.next().is_none().then_some(parts)
}
fn label([a, b, c]: Version) -> String {
    format!("{a}.{b}.{c}")
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Range {
    min_version: String,
    max_version: String,
}
impl Range {
    fn bounds(&self) -> Option<std::ops::RangeInclusive<Version>> {
        let low = parse(&self.min_version)?;
        let high = parse(&self.max_version)?;
        (low <= high).then_some(low..=high)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Contract {
    pub host: String,
    pub sdk: String,
    pub host_range: Range,
    pub sdk_range: Range,
}
impl Contract {
    pub fn select(manifest: &Value) -> Result<Self, &'static str> {
        let host: Range =
            serde_json::from_value(manifest["host_application"].clone()).map_err(|_| HOST_RANGE)?;
        let sdk: Range = serde_json::from_value(manifest["sdk"].clone()).map_err(|_| SDK_RANGE)?;
        Self::choose(host, sdk)
    }

    fn choose(host_range: Range, sdk_range: Range) -> Result<Self, &'static str> {
        let hosts = host_range.bounds().ok_or(HOST_RANGE)?;
        let sdks = sdk_range.bounds().ok_or(SDK_RANGE)?;
        let mut reason = HOST_UNAVAILABLE;
        for &(minor, first, last, floor) in SERIES {
            let Some(host) = (first..=last)
                .rev()
                .map(|n| [1, minor, n])
                .find(|h| hosts.contains(h))
            else {
                continue;
            };
            reason = SDK_UNAVAILABLE;
            // Keep the host's declared minimum where possible. If a plugin
            // requires a later SDK, use the first matching published release.
            let Some(&sdk) = SDKS.iter().find(|&&v| v >= floor && sdks.contains(&v)) else {
                continue;
            };
            return Ok(Self {
                host: label(host),
                sdk: label(sdk),
                host_range,
                sdk_range,
            });
        }
        // The archive also contains v2 plugins targeting the pre-1.3
        // host. Do not invent a compatible MaiBot version or override any
        // 1.3/1.4 host floor. Only the independent SDK facade is available.
        if *hosts.start() >= [1, 0, 0] && *hosts.end() < [1, 3, 0] {
            let sdk = SDKS
                .iter()
                .rev()
                .find(|sdk| sdks.contains(sdk))
                .ok_or(SDK_UNAVAILABLE)?;
            return Ok(Self {
                host: "sdk-only".into(),
                sdk: label(*sdk),
                host_range,
                sdk_range,
            });
        }
        Err(reason)
    }

    pub fn sdk_only(&self) -> bool {
        self.host == "sdk-only"
    }

    pub fn valid(&self) -> bool {
        Self::choose(self.host_range.clone(), self.sdk_range.clone()).as_ref() == Ok(self)
    }
    pub fn matches(&self, q: &str) -> bool {
        format!("maibot {} sdk {}", self.host, self.sdk).contains(q)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn both_bounds_and_the_host_floor_control_the_selected_pair() {
        let select = |first, last, sdk_min, sdk_max| {
            Contract::select(&json!({
                "host_application":{"min_version":first,"max_version":last},
                "sdk":{"min_version":sdk_min,"max_version":sdk_max}
            }))
        };
        for (min, max, floor, ceiling, want_host, want_sdk) in [
            ("1.3.0", "1.3.99", "2.8.2", "2.99.99", "1.3.19", "2.20.0"),
            ("1.3.0", "1.3.99", "2.13.0", "2.15.99", "1.3.12", "2.13.0"),
            ("1.3.0", "1.4.99", "2.22.0", "2.22.99", "1.4.3", "2.22.1"),
            ("1.4.4", "1.4.9", "2.23.0", "2.23.0", "1.4.9", "2.23.0"),
            ("1.4.11", "1.4.11", "2.24.0", "2.24.0", "1.4.11", "2.24.0"),
        ] {
            let mut selected = select(min, max, floor, ceiling).unwrap();
            assert!(selected.valid());
            assert_eq!(selected.host, want_host);
            assert_eq!(selected.sdk, want_sdk);
            selected.sdk = "2.99.99".into();
            assert!(!selected.valid());
        }
        assert_eq!(
            select("1.3.20", "1.3.99", "2.8.0", "2.99.99"),
            Err(HOST_UNAVAILABLE)
        );
        assert_eq!(
            select("1.4.3", "1.4.11", "2.8.0", "2.22.0"),
            Err(SDK_UNAVAILABLE)
        );
        assert_eq!(
            select("1.3.0", "1.4.11", "2.18.0", "2.18.99"),
            Err(SDK_UNAVAILABLE)
        );
        assert_eq!(
            select("1.4.2", "1.3.4", "2.8.0", "2.99.99"),
            Err(HOST_RANGE)
        );
        assert_eq!(select("1.3.0", "1.4.9", "2.20.0", "2.12.0"), Err(SDK_RANGE));
        assert_eq!(select("1.3.0", "1.4.9", "2.*", "2.99.99"), Err(SDK_RANGE));
    }
}
