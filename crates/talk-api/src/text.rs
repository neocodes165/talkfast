use std::fmt;

// Text for the user, built in the core and translated in the UI: an English template
// (gettext msgid) with named `{placeholders}`, or raw text that cannot be translated,
// e.g. a server or library message. Display renders the English text for logs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Text {
    Template {
        template: &'static str,
        args: Vec<(&'static str, Text)>,
    },
    Raw(String),
}

// Marks a template for xgettext (keyword `tr`, see README "Translations").
pub fn tr(template: &'static str) -> Text {
    Text::Template {
        template,
        args: Vec::new(),
    }
}

impl Text {
    pub fn arg(mut self, name: &'static str, value: impl Into<Text>) -> Self {
        if let Self::Template { args, .. } = &mut self {
            args.push((name, value.into()));
        }
        self
    }

    // `translate` maps a template to its translation; arguments are rendered first.
    pub fn render(&self, translate: &dyn Fn(&'static str) -> String) -> String {
        match self {
            Self::Raw(text) => text.clone(),
            // One pass over the translated template, so text filled into one placeholder
            // is never searched for the next one.
            Self::Template { template, args } => {
                let translated = translate(template);
                let mut out = String::with_capacity(translated.len());
                let mut rest = translated.as_str();
                while let Some(start) = rest.find('{') {
                    out.push_str(&rest[..start]);
                    let after = &rest[start + 1..];
                    let value = after.find('}').and_then(|end| {
                        let name = &after[..end];
                        args.iter()
                            .find(|(arg, _)| *arg == name)
                            .map(|(_, value)| (end, value.render(translate)))
                    });
                    match value {
                        Some((end, value)) => {
                            out.push_str(&value);
                            rest = &after[end + 1..];
                        }
                        None => {
                            out.push('{');
                            rest = after;
                        }
                    }
                }
                out.push_str(rest);
                out
            }
        }
    }
}

impl From<String> for Text {
    fn from(text: String) -> Self {
        Self::Raw(text)
    }
}

impl From<&str> for Text {
    fn from(text: &str) -> Self {
        Self::Raw(text.to_owned())
    }
}

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.render(&|template| template.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_nested_arguments_through_the_translation() {
        let text =
            tr("Could not save: {error}").arg("error", tr("Not found {what}").arg("what", "x"));
        assert_eq!(text.to_string(), "Could not save: Not found x");
        let german = text.render(&|t| match t {
            "Could not save: {error}" => "Nicht gespeichert: {error}".to_owned(),
            other => other.to_owned(),
        });
        assert_eq!(german, "Nicht gespeichert: Not found x");
    }

    #[test]
    fn filled_text_is_not_searched_for_later_placeholders() {
        let text = tr("{first} {second}")
            .arg("first", "a {second}")
            .arg("second", "b");
        assert_eq!(text.to_string(), "a {second} b");
        assert_eq!(tr("x {unknown} {").to_string(), "x {unknown} {");
    }

    #[test]
    fn raw_text_keeps_braces() {
        let text = tr("Reason: {reason}").arg("reason", "a {reason} b");
        assert_eq!(text.to_string(), "Reason: a {reason} b");
    }
}
