//! Shared startup arguments for native renderer and designer previews.
use anyhow::{Context, Result, bail, ensure};
use std::{fs, path::PathBuf};
use violet_gpu::gpu::{Filter, Style, Sun};

#[derive(Default)]
pub struct StyleOptions {
    sun: Option<(f32, f32)>,
    size: Option<u32>,
    filter: Option<Filter>,
    shader: Option<PathBuf>,
}

impl StyleOptions {
    pub const HELP: &str = "Session lighting and shading
  --sun AZIMUTH,ELEVATION  Degrees toward the sun, clockwise from -Z toward +X. Elevation in (0,90].
  --shadow-size 0|512|1024|2048|4096  Requires --sun. Default 2048, 0 disables shadows.
  --shadow-filter hard|pcf|soft  Requires --sun. Default pcf.
  --shader PATH  UTF-8 WGSL shading hook, usable with or without --sun.";

    /// Consume a single style option. Other flags and their arguments are
    /// left to the host command, which has its own modes and input paths.
    pub fn consume(&mut self, flag: &str, args: &mut impl Iterator<Item = String>) -> Result<bool> {
        let mut value = || {
            args.next()
                .with_context(|| format!("Missing value for {flag}"))
        };
        match flag {
            "--sun" => {
                ensure!(self.sun.is_none(), "Duplicate {flag}");
                let value = value()?;
                let (a, e) = value
                    .split_once(',')
                    .context("--sun expects AZIMUTH,ELEVATION in degrees")?;
                let azimuth: f32 = a.trim().parse().context("Invalid --sun azimuth")?;
                let elevation: f32 = e.trim().parse().context("Invalid --sun elevation")?;
                ensure!(azimuth.is_finite(), "--sun azimuth must be finite");
                ensure!(
                    elevation > 0. && elevation <= 90.,
                    "--sun elevation must be in (0,90]"
                );
                self.sun = Some((azimuth, elevation));
            }
            "--shadow-size" => {
                ensure!(self.size.is_none(), "Duplicate {flag}");
                self.size = Some(match value()?.parse::<u32>() {
                    Ok(n @ (0 | 512 | 1024 | 2048 | 4096)) => n,
                    _ => bail!("--shadow-size expects 0, 512, 1024, 2048 or 4096"),
                });
            }
            "--shadow-filter" => {
                ensure!(self.filter.is_none(), "Duplicate {flag}");
                self.filter = Some(match value()?.as_str() {
                    "hard" => Filter::Hard,
                    "pcf" => Filter::Pcf,
                    "soft" => Filter::Soft,
                    _ => bail!("--shadow-filter expects hard, pcf or soft"),
                });
            }
            "--shader" => {
                ensure!(self.shader.is_none(), "Duplicate {flag}");
                let value = value()?;
                ensure!(!value.is_empty(), "Missing --shader path");
                self.shader = Some(value.into());
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// Load shader source once at startup. No GPU device is needed here.
    pub fn finish(self, restricted_by: Option<&str>) -> Result<Style> {
        ensure!(
            self.sun.is_some() || (self.size.is_none() && self.filter.is_none()),
            "--shadow-size and --shadow-filter require --sun"
        );
        if let Some(mode) = restricted_by {
            ensure!(
                self.sun.is_none() && self.shader.is_none(),
                "{mode} excludes --sun and --shader"
            );
        }
        let sun = self.sun.map(|(azimuth, elevation)| Sun {
            azimuth,
            elevation,
            size: self.size.unwrap_or(2048),
            filter: self.filter.unwrap_or(Filter::Pcf),
        });
        let shader = if let Some(path) = self.shader {
            let mut text = fs::read_to_string(&path)
                .with_context(|| format!("Reading UTF-8 --shader file {}", path.display()))?;
            if text.starts_with('\u{feff}') {
                text.remove(0);
            }
            ensure!(
                !text.trim().is_empty(),
                "Empty --shader file {}",
                path.display()
            );
            Some(text)
        } else {
            None
        };
        Ok(Style { sun, shader })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_flags_do_not_consume_values_and_style_values_are_required() -> Result<()> {
        let mut style = StyleOptions::default();
        let mut args = std::iter::once("intel".to_owned());
        assert!(!style.consume("--gpu", &mut args)?);
        assert_eq!(args.next().as_deref(), Some("intel"));
        for flag in ["--sun", "--shader", "--shadow-size", "--shadow-filter"] {
            assert!(style.consume(flag, &mut args).is_err());
        }
        Ok(())
    }

    fn style(args: &[(&str, &str)], restricted_by: Option<&str>) -> Result<Style> {
        let mut options = StyleOptions::default();
        for &(flag, value) in args {
            assert!(options.consume(flag, &mut std::iter::once(value.to_owned()))?);
        }
        options.finish(restricted_by)
    }

    #[test]
    fn sun_defaults_and_shadow_overrides_are_order_independent() -> Result<()> {
        let plain = style(&[], None)?;
        assert!(plain.sun.is_none() && plain.shader.is_none());
        let sun = style(&[("--sun", "-450.5, 90")], None)?.sun.unwrap();
        assert_eq!((sun.azimuth, sun.elevation), (-450.5, 90.));
        assert_eq!(sun.size, 2048);
        assert!(matches!(sun.filter, Filter::Pcf));
        for (size, filter) in [
            ("0", "hard"),
            ("512", "pcf"),
            ("1024", "soft"),
            ("2048", "soft"),
            ("4096", "hard"),
        ] {
            let sun = style(
                &[
                    ("--shadow-filter", filter),
                    ("--sun", "135,0.5"),
                    ("--shadow-size", size),
                ],
                None,
            )?
            .sun
            .unwrap();
            assert_eq!(sun.size.to_string(), size);
            assert!(matches!(
                (sun.filter, filter),
                (Filter::Pcf, "pcf") | (Filter::Hard, "hard") | (Filter::Soft, "soft")
            ));
        }
        Ok(())
    }

    #[test]
    fn shader_source_loads_with_or_without_sun() -> Result<()> {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../gpu/src/lightmap.wgsl");
        let shader = ("--shader", path);
        let hook = style(&[shader], None)?;
        assert!(hook.sun.is_none());
        assert_eq!(
            hook.shader.as_deref(),
            Some(include_str!("../../gpu/src/lightmap.wgsl"))
        );
        let both = style(&[shader, ("--sun", "0,45")], None)?;
        assert!(both.sun.is_some());
        assert_eq!(hook.shader, both.shader);
        for mode in ["--prepare", "--audit"] {
            assert!(style(&[], Some(mode)).is_ok());
            assert!(style(&[shader], Some(mode)).is_err());
            assert!(style(&[("--sun", "0,45")], Some(mode)).is_err());
        }
        assert!(style(&[("--shader", "")], None).is_err());
        assert!(style(&[("--shader", "missing/no-such-shader.wgsl")], None).is_err());
        Ok(())
    }

    #[test]
    fn invalid_sun_and_shadow_options_fail_before_rendering() {
        for value in [
            "45", "1,2,3", ",30", "nan,45", "inf,45", "0,NaN", "1,+inf", "0,-1", "0,0", "0,91",
        ] {
            assert!(style(&[("--sun", value)], None).is_err(), "{value}");
        }
        let sun = ("--sun", "180,45");
        assert!(style(&[sun, sun], None).is_err());
        assert!(style(&[("--shadow-size", "0")], None).is_err());
        assert!(style(&[("--shadow-filter", "pcf")], None).is_err());
        for bad in [
            ("--shadow-size", "256"),
            ("--shadow-size", "8192"),
            ("--shadow-size", "-1"),
            ("--shadow-filter", "blur"),
        ] {
            assert!(style(&[sun, bad], None).is_err(), "{bad:?}");
        }
    }
}
