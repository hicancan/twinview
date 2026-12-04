//! Time-to-sun conversion for the shared renderer. Geographic angles are
//! measured clockwise from true north and exclude atmospheric refraction.
use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Datelike, FixedOffset, NaiveDateTime, TimeZone, Timelike, Utc};
use glam::{DVec3, Vec3};

/// Legacy location for older manifests without a georeferenced origin.
pub(crate) const XIANLIN_FALLBACK: [f64; 2] = [118.93, 32.11];

fn utc(iso: &str) -> Result<DateTime<Utc>> {
    // Existing offset-free view times mean Beijing wall clock, never host time.
    let beijing = FixedOffset::east_opt(8 * 3600).unwrap();
    let t = DateTime::parse_from_rfc3339(iso).or_else(|_| {
        NaiveDateTime::parse_from_str(iso, "%Y-%m-%dT%H:%M:%S%.f")
            .or_else(|_| NaiveDateTime::parse_from_str(iso, "%Y-%m-%dT%H:%M"))
            .map(|t| beijing.from_local_datetime(&t).single().unwrap())
    });
    t.map(|t| t.with_timezone(&Utc))
        .with_context(|| format!("invalid ISO time: {iso}"))
}

/// Topocentric east/north/up direction, before map-grid rotation.
///
/// NOAA's Julian-century solar-position calculation (apparent ecliptic
/// longitude/obliquity, not apparent atmospheric altitude). Using the UTC
/// instant directly avoids fractional-year discontinuities at New Year or
/// leap days. Ground elevation/parallax corrections are negligible for the
/// renderer's angular budget; this is not a survey or weather predictor.
pub(crate) fn direction(iso: &str, [longitude, latitude]: [f64; 2]) -> Result<Vec3> {
    ensure!(
        (-180. ..=180.).contains(&longitude) && (-90. ..=90.).contains(&latitude),
        "invalid solar longitude/latitude"
    );
    let t = utc(iso)?;
    ensure!((1900..=2100).contains(&t.year()), "solar date outside 1900–2100");
    let fraction = f64::from(t.nanosecond()) / 1e9;
    let jd = 2440587.5 + (t.timestamp() as f64 + fraction) / 86400.;
    let century = (jd - 2451545.) / 36525.;
    let lon_mean = (280.46646 + century * (36000.76983 + century * 0.0003032))
        .rem_euclid(360.)
        .to_radians();
    let anomaly =
        (357.52911 + century * (35999.05029 - 0.0001537 * century)).to_radians();
    let eccentricity = 0.016708634 - century * (0.000042037 + 0.0000001267 * century);
    let center_deg = anomaly.sin() * (1.914602 - century * (0.004817 + 0.000014 * century))
        + (2. * anomaly).sin() * (0.019993 - 0.000101 * century)
        + (3. * anomaly).sin() * 0.000289;
    let omega = (125.04 - 1934.136 * century).to_radians();
    let apparent_lon = lon_mean + (center_deg - 0.00569 - 0.00478 * omega.sin()).to_radians();
    let mean_obliquity = 23.
        + (26. + (21.448 - century * (46.815 + century * (0.00059 - 0.001813 * century))) / 60.)
            / 60.;
    let obliquity = (mean_obliquity + 0.00256 * omega.cos()).to_radians();
    let declination = (obliquity.sin() * apparent_lon.sin()).asin();
    let y = (0.5 * obliquity).tan().powi(2);
    let equation_minutes = 4.
        * (y * (2. * lon_mean).sin() - 2. * eccentricity * anomaly.sin()
            + 4. * eccentricity * y * anomaly.sin() * (2. * lon_mean).cos()
            - 0.5 * y * y * (4. * lon_mean).sin()
            - 1.25 * eccentricity * eccentricity * (2. * anomaly).sin())
        .to_degrees();
    let minute = f64::from(t.num_seconds_from_midnight()) / 60. + fraction / 60.;
    let hour_angle =
        ((minute + equation_minutes + 4. * longitude).rem_euclid(1440.) / 4. - 180.)
            .to_radians();
    let (sin_lat, cos_lat) = latitude.to_radians().sin_cos();
    let (sin_dec, cos_dec) = declination.sin_cos();
    let (sin_ha, cos_ha) = hour_angle.sin_cos();
    Ok(DVec3::new(
        -cos_dec * sin_ha,
        cos_lat * sin_dec - sin_lat * cos_dec * cos_ha,
        sin_lat * sin_dec + cos_lat * cos_dec * cos_ha,
    )
    .normalize()
    .as_vec3())
}

pub(crate) fn on_campus_grid(iso: &str, origin: Option<[f64; 2]>) -> Result<Vec3> {
    let geo = direction(iso, origin.unwrap_or(XIANLIN_FALLBACK))?;
    let Some(at) = origin else { return Ok(geo) };
    // The compass in the existing scene camera rotates by the same local
    // true-to-grid correction. X/Y are UTM 50N grid east/north, not true ENU.
    let (s, c) = crate::camera::true_north_rotation(at).sin_cos();
    Ok(Vec3::new(
        c as f32 * geo.x - s as f32 * geo.y,
        s as f32 * geo.x + c as f32 * geo.y,
        geo.z,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enu(azimuth: f64, elevation: f64) -> Vec3 {
        let (az_sin, az_cos) = azimuth.to_radians().sin_cos();
        let (el_sin, el_cos) = elevation.to_radians().sin_cos();
        Vec3::new((az_sin * el_cos) as f32, (az_cos * el_cos) as f32, el_sin as f32)
    }

    #[test]
    fn matches_jpl_horizons_airless_sun() {
        // Horizons target 10, coord@399, WGS84 east lon / lat / altitude km,
        // quantity 4 (apparent azimuth/elevation), explicitly airless. See SOLAR.md.
        for (time, az, alt) in [
            ("2026-06-21T01:00:00Z", 89.896903, 48.276188),
            ("2026-06-21T04:00:00Z", 170.903184, 81.226025),
            ("2026-06-21T16:00:00Z", 358.294326, -34.435066),
            ("2026-12-21T09:00:00Z", 242.107951, -0.162826),
        ] {
            let found = direction(time, XIANLIN_FALLBACK).unwrap();
            let expected = enu(az, alt);
            // Angle from chord length remains stable at small angles in f32.
            let error = (2. * (found.distance(expected) * 0.5).asin()).to_degrees();
            println!("{time} JPL angular error: {error:.5} deg");
            assert!(error < 0.06, "{time}: {error:.5} deg");
        }
    }

    #[test]
    fn offsets_rollovers_and_authored_anchor() {
        let p = XIANLIN_FALLBACK;
        let same_instant = [
            "2028-03-01T01:04:09.875+08:00",
            "2028-02-29T17:04:09.875Z",
            "2028-03-01T01:04:09.875",
        ];
        let sun = direction(same_instant[0], p).unwrap();
        for instant in &same_instant[1..] {
            assert!(sun.abs_diff_eq(direction(instant, p).unwrap(), 1e-6));
        }
        assert!(direction("2028-03-01T01:04", p)
            .unwrap()
            .abs_diff_eq(direction("2028-02-29T17:04:00Z", p).unwrap(), 1e-6));
        assert!(sun.distance(direction(same_instant[0], [0., 32.11]).unwrap()) > 0.8);
        assert!(direction(same_instant[0], [p[0], 91.]).is_err());
        assert!(direction("not a date", p).is_err());
    }

    #[test]
    fn campus_rotation_preserves_elevation_and_reference_fallback() {
        let iso = "2026-12-21T09:00:00Z";
        let geo = direction(iso, XIANLIN_FALLBACK).unwrap();
        let grid = on_campus_grid(iso, Some(XIANLIN_FALLBACK)).unwrap();
        assert!(grid.abs_diff_eq(grid.normalize(), 1e-6));
        assert!((geo.z - grid.z).abs() < 1e-6);
        let angle = ((grid.y.atan2(grid.x) - geo.y.atan2(geo.x) + std::f32::consts::PI)
            .rem_euclid(std::f32::consts::TAU)
            - std::f32::consts::PI)
            .to_degrees();
        assert!((1.01..1.04).contains(&angle));
        assert_eq!(on_campus_grid(iso, None).unwrap(), geo);
    }
}
