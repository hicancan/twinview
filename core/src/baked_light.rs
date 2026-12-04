//! Optional offline ground sky visibility. Keeps direct shadows time-dependent.
use anyhow::{ensure, Context, Result};
use serde::Deserialize;

const MAX_SIDE: u32 = 128;

#[derive(Deserialize)]
pub struct BakedGroundLight {
    format: String,
    size: [u32; 2],
    bounds_m: [f32; 4],
    grade_m: [f32; 2],
    rg8_hex: String,
}

impl BakedGroundLight {
    pub(crate) fn validate(&self) -> Result<()> {
        let [w, h] = self.size;
        let [west, south, east, north] = self.bounds_m;
        let [lo, hi] = self.grade_m;
        ensure!(
            self.format == "twin-ground-sky/1"
                && (1..=MAX_SIDE).contains(&w)
                && (1..=MAX_SIDE).contains(&h)
                && self.bounds_m.iter().chain(&self.grade_m).all(|v| v.is_finite() && v.abs() <= 100_000.)
                && east - west >= 0.01 && north - south >= 0.01 && hi >= lo
                && self.rg8_hex.len() == (4 * w * h) as usize
                && self.rg8_hex.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')),
            "invalid baked ground-light texture"
        );
        Ok(())
    }
    pub(crate) fn pixels(&self) -> Result<Vec<u8>> {
        self.validate()?;
        self.rg8_hex.as_bytes().chunks_exact(2).map(|p| {
            let hex = std::str::from_utf8(p).context("non-ASCII texture data")?;
            u8::from_str_radix(hex, 16).context("invalid texture byte")
        }).collect()
    }
    pub(crate) fn size(&self) -> [u32; 2] {
        self.size
    }
    pub(crate) fn mapping(&self) -> [f32; 4] {
        let [west, south, east, north] = self.bounds_m;
        [west, south, (east - west).recip(), (north - south).recip()]
    }
    pub(crate) fn grade(&self) -> [f32; 4] {
        let [lo, hi] = self.grade_m;
        [lo, hi - lo, 1., 0.]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exact_little_channel_order_and_bounded_mapping() {
        let v: BakedGroundLight = serde_json::from_value(json!({
            "format": "twin-ground-sky/1", "size": [2,1],
            "bounds_m": [-4,3,4,7], "grade_m": [-2,9], "rg8_hex": "ff008bfe"
        })).unwrap();
        assert_eq!(v.pixels().unwrap(), [255,0,139,254]);
        assert_eq!(v.mapping(), [-4.,3.,0.125,0.25]);
        assert_eq!(v.grade(), [-2.,11.,1.,0.]);
    }

    #[test]
    fn invalid_descriptor_does_not_reach_gpu() {
        let good = json!({
            "format":"twin-ground-sky/1","size":[1,1],
            "bounds_m":[0,0,4,4],"grade_m":[0,1],"rg8_hex":"ff00"
        });
        for (field, value) in [
            ("size", json!([129,1])), ("size", json!([0,1])),
            ("rg8_hex", json!("fΔ0")), ("rg8_hex", json!("ff0000")),
            ("bounds_m", json!([4,0,4,4])), ("grade_m", json!([2,1])),
            ("format", json!("twin-ground-sky/2"))
        ] {
            let mut bad = good.clone();
            bad[field] = value;
            let v: BakedGroundLight = serde_json::from_value(bad).unwrap();
            assert!(v.pixels().is_err(), "{field}");
        }
    }
}
