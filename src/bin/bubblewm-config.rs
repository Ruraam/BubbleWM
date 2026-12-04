//! Command line configuration front-end used by `bubble-settings`.
//!
//! The tool edits the same typed TOML file as the compositor, validates the
//! result before writing it atomically, and asks a running compositor to
//! reload through the local IPC socket.

use anyhow::{Context, Result, bail};
use bubble_ipc::{Request, Response, unix};
use bubblewm::{
    animation::AnimationEngine,
    config::{Config, ConfigFiles},
    icons,
    theme::{Rgb, ThemeOptions, generate_from_path, glass_colors, manual_palette},
};
use serde_json::{Value as Json, json};
use std::{
    env,
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, Instant},
};

const USAGE: &str = "\
bubblewm-config — configure BubbleWM

Usage:
  bubblewm-config [--config PATH] get <key>
  bubblewm-config [--config PATH] set <key> <value>
  bubblewm-config [--config PATH] unset <key>
  bubblewm-config [--config PATH] list
  bubblewm-config [--config PATH] reset
  bubblewm-config [--config PATH] apply
  bubblewm-config appearance <get|preview|icons|save>
  bubblewm-config appearance motion <open|close|minimize|workspace>
  bubblewm-config settings <get|save>

Keys use dotted TOML paths, for example:
  effects.animations
  effects.animation_duration
  decoration.corner_radius
  theme.palette_style
  bar.show_wifi

Values are parsed as TOML when possible and fall back to plain strings.
`apply` reloads a running compositor through its control socket.
";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("bubblewm-config: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let mut arguments = env::args().skip(1).peekable();
    let mut explicit_path = None;
    let mut command = None;

    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                return Ok(());
            }
            "-V" | "--version" => {
                println!("bubblewm-config {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--config" => {
                explicit_path = Some(PathBuf::from(
                    arguments.next().context("--config requires a path")?,
                ));
            }
            other if other.starts_with('-') => bail!("unknown option: {other}"),
            other => {
                command = Some(other.to_owned());
                break;
            }
        }
    }

    let command = command.context("missing command; try --help")?;
    let files = ConfigFiles::client(explicit_path);

    match command.as_str() {
        "get" => {
            let key = arguments.next().context("get requires a key")?;
            let raw = current_values(&files)?;
            let value =
                lookup(&raw, &key).with_context(|| format!("unknown configuration key: {key}"))?;
            println!("{}", display_value(value)?);
            Ok(())
        }
        "set" => {
            let key = arguments.next().context("set requires a key")?;
            ensure_editable(&files, &key)?;
            let value = arguments.next().context("set requires a value")?;
            let mut raw = files.local_values()?;
            let parsed = parse_value(&value);
            insert(&mut raw, &key, parsed)
                .with_context(|| format!("cannot set configuration key: {key}"))?;
            files.save_values(raw)?;
            Ok(())
        }
        "unset" => {
            let key = arguments.next().context("unset requires a key")?;
            let mut raw = files.local_values()?;
            let defaults = toml::Value::try_from(Config::default())?;
            match lookup(&defaults, &key)
                .cloned()
                .filter(|_| files.session_path().is_none())
            {
                Some(default) => insert(&mut raw, &key, default),
                None => remove(&mut raw, &key),
            }
            .with_context(|| format!("cannot unset configuration key: {key}"))?;
            files.save_values(raw)?;
            Ok(())
        }
        "list" => {
            let raw = current_values(&files)?;
            let mut lines = Vec::new();
            flatten(&raw, String::new(), &mut lines);
            lines.sort_by(|left, right| left.0.cmp(&right.0));
            for (key, value) in lines {
                println!("{key} {value}");
            }
            Ok(())
        }
        "reset" => {
            files.save_values(toml::Value::Table(Default::default()))?;
            println!("{}", files.local_path().display());
            Ok(())
        }
        "apply" => apply(),
        "appearance" => {
            let operation = arguments.next().context("missing appearance operation")?;
            if operation == "motion" {
                let kind = arguments.next().context("missing transition type")?;
                let config = files.effective(read_changes(&files, true)?)?;
                println!("{}", preview_motion(&config, &kind)?);
                Ok(())
            } else {
                appearance(&files, &operation)
            }
        }
        "settings" => settings(
            &files,
            &arguments.next().context("missing settings operation")?,
        ),
        other => bail!("unknown command: {other}; try --help"),
    }
}

fn current_values(files: &ConfigFiles) -> Result<toml::Value> {
    if files.session_path().is_some() {
        Ok(toml::Value::try_from(files.load()?)?)
    } else {
        files.local_values()
    }
}

fn ensure_editable(files: &ConfigFiles, key: &str) -> Result<()> {
    let key = key
        .split('.')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    if files.session_path().is_some()
        && matches!(
            key.as_slice(),
            ["core", "backend"] | ["lock", "pam_service"]
        )
    {
        bail!(
            "{} is set by the administrator for managed sessions",
            key.join(".")
        );
    }
    Ok(())
}

fn settings(files: &ConfigFiles, operation: &str) -> Result<()> {
    let value = match operation {
        "get" => json!({"config": files.load()?, "managed": files.session_path().is_some()}),
        "save" => save_settings(files, read_changes(files, false)?)?,
        _ => bail!("unknown settings operation: {operation}"),
    };
    println!("{}", serde_json::to_string(&value)?);
    Ok(())
}

fn read_changes(files: &ConfigFiles, appearance_only: bool) -> Result<toml::Value> {
    let changes: serde_json::Map<String, Json> =
        serde_json::from_reader(io::stdin().lock()).context("invalid settings changes")?;
    let mut local = files.local_values()?;
    for (section, fields) in changes {
        anyhow::ensure!(
            !appearance_only || matches!(section.as_str(), "theme" | "wallpaper" | "effects"),
            "unsupported appearance section: {section}"
        );
        let fields = fields.as_object().context("expected a table of settings")?;
        for (key, value) in fields {
            let key = format!("{section}.{key}");
            ensure_editable(files, &key)?;
            if value.is_null() {
                remove(&mut local, &key)?;
            } else {
                insert(&mut local, &key, serde_json::from_value(value.clone())?)?;
            }
        }
    }
    Ok(local)
}

fn save_settings(files: &ConfigFiles, local: toml::Value) -> Result<Json> {
    files.save_values(local)?;
    Ok(match apply() {
        Ok(()) => json!({"applied": true}),
        Err(error) => json!({"applied": false, "message": format!("{error:#}")}),
    })
}

fn appearance(files: &ConfigFiles, operation: &str) -> Result<()> {
    if operation == "icons" {
        let palette: Json = serde_json::from_reader(io::stdin().lock())?;
        let color = |role: &str| -> Result<Rgb> {
            let value = palette[role]
                .as_str()
                .context("missing icon palette role")?;
            Rgb::from_hex(value)
        };
        let png = icons::catalogue(color("surface")?, color("accent")?, color("text")?)?;
        io::stdout().lock().write_all(&png)?;
        return Ok(());
    }
    let value = match operation {
        "get" => {
            let config = files.load()?;
            json!({
                "theme": config.theme,
                "wallpaper": config.wallpaper,
                "effects": config.effects,
            })
        }
        "preview" => preview_palette(&files.effective(read_changes(files, true)?)?)?,
        "save" => save_settings(files, read_changes(files, true)?)?,
        _ => bail!("unknown appearance operation: {operation}"),
    };
    serde_json::to_writer(io::stdout().lock(), &value)?;
    println!();
    Ok(())
}

fn preview_palette(config: &Config) -> Result<Json> {
    let mut warning = None;
    let theme = if config.wallpaper.enabled && config.theme.source == "wallpaper" {
        match generate_from_path(
            Path::new(&config.wallpaper.path),
            &ThemeOptions::from(&config.theme),
        ) {
            Ok(theme) => theme,
            Err(error) => {
                warning = Some(format!("{error:#}"));
                manual_palette(&config.theme)
            }
        }
    } else {
        manual_palette(&config.theme)
    };
    let c = &theme.colors;
    let glass = glass_colors(config, Some(&theme));
    Ok(json!({
        "adaptive": theme.diagnostics.sampled_pixels > 0,
        "warning": warning,
        "target": theme.contrast_target,
        "background": c.background.to_hex(),
        "foreground": c.on_background.to_hex(),
        "surface": c.surface.to_hex(),
        "surface_elevated": c.surface_elevated.to_hex(),
        "surface_variant": c.surface_variant.to_hex(),
        "text": c.on_surface.to_hex(),
        "accent": c.primary.to_hex(),
        "outline": c.outline.to_hex(),
        "outline_variant": c.outline_variant.to_hex(),
        "success": c.success.to_hex(),
        "warning_color": c.warning.to_hex(),
        "glass": glass.tint.to_hex(),
        "glass_text": glass.text.to_hex(),
        "glass_border": glass.border.to_hex(),
        "glass_highlight": glass.highlight.to_hex(),
        "accent_text": c.on_primary.to_hex(),
        "contrast": {
            "background": theme.diagnostics.on_background_contrast,
            "surface": theme.diagnostics.on_surface_contrast,
            "accent": theme.diagnostics.on_primary_contrast,
        },
    }))
}

fn preview_motion(config: &Config, kind: &str) -> Result<Json> {
    let mut engine = AnimationEngine::new(&config.effects);
    let id = 1;
    match kind {
        "open" => {
            engine.begin_open(id);
        }
        "close" => {
            engine.begin_close(id);
        }
        "minimize" => {
            engine.begin_minimize(id);
        }
        "workspace" => engine.begin_workspace(1.0),
        _ => bail!("unknown transition type: {kind}"),
    }
    let start = Instant::now();
    let duration = u64::from(config.effects.animation_duration);
    let frames: Vec<_> = (0..=60)
        .map(|index| {
            let time = start + Duration::from_millis(duration * index / 60);
            let transform = if kind == "workspace" {
                engine.workspace_transform(time)
            } else {
                engine.window_transform(id, time)
            };
            [
                transform.scale,
                transform.alpha,
                transform.offset_x,
                transform.offset_y,
            ]
        })
        .collect();
    let animated = frames.windows(2).any(|pair| pair[0] != pair[1]);
    Ok(json!({"duration": if animated { duration } else { 0 }, "frames": frames}))
}

fn parse_value(value: &str) -> toml::Value {
    // A bare scalar is not a valid TOML document, so parse it as the value of
    // a synthetic key. Plain words such as `zoom` fall back to a string.
    toml::from_str::<toml::Table>(&format!("value = {value}"))
        .ok()
        .and_then(|mut table| table.remove("value"))
        .unwrap_or_else(|| toml::Value::String(value.to_owned()))
}

fn lookup<'a>(root: &'a toml::Value, key: &str) -> Option<&'a toml::Value> {
    let mut current = root;
    for segment in key.split('.').filter(|segment| !segment.is_empty()) {
        current = current.get(segment)?;
    }
    Some(current)
}

fn insert(root: &mut toml::Value, key: &str, value: toml::Value) -> Result<()> {
    let segments = key
        .split('.')
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>();
    if segments.is_empty() {
        bail!("empty key");
    }
    let mut current = root;
    for segment in &segments[..segments.len() - 1] {
        let table = current
            .as_table_mut()
            .context("configuration path is not a table")?;
        current = table
            .entry((*segment).to_owned())
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    }
    let table = current
        .as_table_mut()
        .context("configuration path is not a table")?;
    table.insert(segments[segments.len() - 1].to_owned(), value);
    Ok(())
}

fn remove(root: &mut toml::Value, key: &str) -> Result<()> {
    let segments = key
        .split('.')
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>();
    if segments.is_empty() {
        bail!("empty key");
    }
    let mut current = root;
    for segment in &segments[..segments.len() - 1] {
        let Some(next) = current.get_mut(*segment) else {
            return Ok(());
        };
        current = next;
    }
    if let Some(table) = current.as_table_mut() {
        table.remove(segments[segments.len() - 1]);
    }
    Ok(())
}

fn display_value(value: &toml::Value) -> Result<String> {
    match value {
        toml::Value::String(text) => Ok(text.clone()),
        toml::Value::Integer(number) => Ok(number.to_string()),
        toml::Value::Float(number) => Ok(number.to_string()),
        toml::Value::Boolean(flag) => Ok(flag.to_string()),
        toml::Value::Datetime(datetime) => Ok(datetime.to_string()),
        _ => bail!("value is not a scalar"),
    }
}

fn flatten(value: &toml::Value, prefix: String, output: &mut Vec<(String, String)>) {
    match value {
        toml::Value::Table(table) => {
            for (key, child) in table {
                let path = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                flatten(child, path, output);
            }
        }
        toml::Value::Array(items) => {
            if let Ok(text) = display_value(value) {
                output.push((prefix, text));
            } else {
                for (index, item) in items.iter().enumerate() {
                    flatten(item, format!("{prefix}.{index}"), output);
                }
            }
        }
        _ => {
            if let Ok(text) = display_value(value) {
                output.push((prefix, text));
            }
        }
    }
}

fn apply() -> Result<()> {
    let socket = unix::default_socket_path().map_err(|error| anyhow::anyhow!("{error}"))?;
    let response = unix::send_request(&socket, Request::ReloadConfig)
        .map_err(|error| anyhow::anyhow!("cannot reach BubbleWM: {error}"))?;
    match response {
        Response::Success { .. } => Ok(()),
        Response::Failure { error } => bail!("BubbleWM rejected the reload: {}", error.message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(value: &toml::Value) -> Result<Config> {
        ConfigFiles::compositor(None, false).effective(value.clone())
    }

    fn sample() -> toml::Value {
        toml::Value::try_from(Config::default()).expect("default configuration")
    }

    #[test]
    fn set_and_get_nested_keys() {
        let mut raw = sample();
        insert(&mut raw, "effects.animation_duration", parse_value("420")).expect("insert");
        assert_eq!(
            lookup(&raw, "effects.animation_duration"),
            Some(&toml::Value::Integer(420))
        );
        let config = decode(&raw).expect("valid configuration");
        assert_eq!(config.effects.animation_duration, 420);
    }

    #[test]
    fn unset_restores_the_default() {
        let mut raw = sample();
        insert(&mut raw, "effects.open_effect", parse_value("burn")).expect("insert");
        let defaults = sample();
        let default = lookup(&defaults, "effects.open_effect")
            .cloned()
            .expect("default");
        insert(&mut raw, "effects.open_effect", default).expect("restore");
        let config = decode(&raw).expect("valid configuration");
        assert_eq!(
            config.effects.open_effect,
            Config::default().effects.open_effect
        );
    }

    #[test]
    fn plain_words_become_strings() {
        assert_eq!(parse_value("cube"), toml::Value::String("cube".to_owned()));
        assert_eq!(parse_value("true"), toml::Value::Boolean(true));
        assert_eq!(parse_value("12"), toml::Value::Integer(12));
        assert_eq!(
            parse_value("#22d3ee"),
            toml::Value::String("#22d3ee".to_owned())
        );
    }

    #[test]
    fn invalid_values_are_rejected_before_saving() {
        let mut raw = sample();
        insert(&mut raw, "effects.animation_duration", parse_value("99999")).expect("insert");
        assert!(decode(&raw).is_err());
    }
}
