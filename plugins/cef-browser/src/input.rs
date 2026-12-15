//! Keys for `press_key`, in the form chrome-devtools-mcp takes them: a key
//! name or character, after modifiers joined with `+` (`Control+Shift+R`).

/// One key press as DevTools' `Input.dispatchKeyEvent` wants it.
#[derive(Debug, PartialEq)]
pub struct Press {
    pub key: String,
    pub code: String,
    pub key_code: u32,
    pub text: Option<String>,
    /// The modifiers held, as `(key name, DevTools bit)`.
    pub modifiers: Vec<(&'static str, u32)>,
}

impl Press {
    pub fn modifier_bits(&self) -> u32 {
        self.modifiers.iter().map(|(_, bit)| bit).sum()
    }
}

fn modifier(name: &str) -> Option<(&'static str, u32)> {
    match name.to_ascii_lowercase().as_str() {
        "alt" | "option" => Some(("Alt", 1)),
        "control" | "ctrl" => Some(("Control", 2)),
        "meta" | "command" | "cmd" | "os" => Some(("Meta", 4)),
        "shift" => Some(("Shift", 8)),
        _ => None,
    }
}

fn named(name: &str) -> Option<(&'static str, &'static str, u32, Option<&'static str>)> {
    Some(match name.to_ascii_lowercase().as_str() {
        "enter" | "return" => ("Enter", "Enter", 13, Some("\r")),
        "tab" => ("Tab", "Tab", 9, None),
        "backspace" => ("Backspace", "Backspace", 8, None),
        "delete" => ("Delete", "Delete", 46, None),
        "escape" | "esc" => ("Escape", "Escape", 27, None),
        "space" | " " => (" ", "Space", 32, Some(" ")),
        "arrowleft" | "left" => ("ArrowLeft", "ArrowLeft", 37, None),
        "arrowup" | "up" => ("ArrowUp", "ArrowUp", 38, None),
        "arrowright" | "right" => ("ArrowRight", "ArrowRight", 39, None),
        "arrowdown" | "down" => ("ArrowDown", "ArrowDown", 40, None),
        "home" => ("Home", "Home", 36, None),
        "end" => ("End", "End", 35, None),
        "pageup" => ("PageUp", "PageUp", 33, None),
        "pagedown" => ("PageDown", "PageDown", 34, None),
        "insert" => ("Insert", "Insert", 45, None),
        _ => return None,
    })
}

/// The Windows virtual-key code CEF takes for a key the host names by its
/// DOM `key` and `code`.
pub fn windows_key_code(key: &str, code: &str) -> u32 {
    if let Some(letter) = code.strip_prefix("Key").filter(|rest| rest.len() == 1) {
        return letter.as_bytes()[0].to_ascii_uppercase() as u32;
    }
    if let Some(digit) = code.strip_prefix("Digit").filter(|rest| rest.len() == 1) {
        return digit.as_bytes()[0] as u32;
    }
    if let Some((_, bit)) = modifier(key) {
        return match bit {
            1 => 18,
            2 => 17,
            4 => 91,
            _ => 16,
        };
    }
    parse(key).map_or(0, |press| press.key_code)
}

/// Reads `Control+Shift+A`, `Enter` or `a`.
pub fn parse(spec: &str) -> Result<Press, String> {
    let parts: Vec<&str> = match spec {
        "+" => vec!["+"],
        _ => spec.split('+').collect(),
    };
    let (last, held) = parts.split_last().ok_or("no key")?;
    let mut modifiers = Vec::new();
    for name in held {
        modifiers.push(modifier(name).ok_or_else(|| format!("unknown modifier {name}"))?);
    }
    let plain = modifiers.iter().all(|(name, _)| *name == "Shift");
    if let Some((name, bit)) = modifier(last) {
        let code = match name {
            "Control" => "ControlLeft",
            "Meta" => "MetaLeft",
            "Alt" => "AltLeft",
            _ => "ShiftLeft",
        };
        let key_code = match name {
            "Shift" => 16,
            "Control" => 17,
            "Alt" => 18,
            _ => 91,
        };
        modifiers.push((name, bit));
        return Ok(Press { key: name.into(), code: code.into(), key_code, text: None, modifiers });
    }
    if let Some((key, code, key_code, text)) = named(last) {
        return Ok(Press {
            key: key.into(),
            code: code.into(),
            key_code,
            text: text.filter(|_| plain).map(str::to_string),
            modifiers,
        });
    }
    if let Some(number) = last
        .strip_prefix(['F', 'f'])
        .and_then(|number| number.parse::<u32>().ok())
        .filter(|number| (1..=24).contains(number))
    {
        return Ok(Press {
            key: format!("F{number}"),
            code: format!("F{number}"),
            key_code: 111 + number,
            text: None,
            modifiers,
        });
    }
    let mut chars = last.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return Err(format!("unknown key {last}"));
    };
    let (code, key_code) = match c {
        'a'..='z' | 'A'..='Z' => (format!("Key{}", c.to_ascii_uppercase()), c.to_ascii_uppercase() as u32),
        '0'..='9' => (format!("Digit{c}"), c as u32),
        _ => (String::new(), 0),
    };
    let shifted = modifiers.iter().any(|(name, _)| *name == "Shift");
    let key = match shifted && c.is_ascii_lowercase() {
        true => c.to_ascii_uppercase().to_string(),
        false => c.to_string(),
    };
    Ok(Press {
        text: Some(key.clone()).filter(|_| plain),
        key,
        code,
        key_code,
        modifiers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_modifiers_are_read() {
        let press = parse("Control+Shift+r").unwrap();
        assert_eq!(press.key, "R");
        assert_eq!(press.code, "KeyR");
        assert_eq!(press.key_code, 82);
        assert_eq!(press.text, None);
        assert_eq!(press.modifier_bits(), 10);
        let enter = parse("Enter").unwrap();
        assert_eq!((enter.key_code, enter.text.as_deref()), (13, Some("\r")));
        assert_eq!(parse("a").unwrap().text.as_deref(), Some("a"));
        assert_eq!(parse("F5").unwrap().key_code, 116);
        assert_eq!(parse("+").unwrap().key, "+");
        assert!(parse("Hyper+a").is_err());
        assert!(parse("abc").is_err());
        assert_eq!(windows_key_code("a", "KeyA"), 65);
        assert_eq!(windows_key_code("Enter", "Enter"), 13);
        assert_eq!(windows_key_code("Shift", "ShiftLeft"), 16);
    }
}
