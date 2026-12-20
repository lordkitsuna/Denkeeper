//! [`FieldDefinition`]: one settings field of a provider implementation.

/// Upstream's `FieldDefinitionAttribute`, with the label and help text
/// already in English.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldDefinition {
    /// The camelCase setting name, also its key in the stored settings.
    pub name: &'static str,
    pub label: String,
    pub help_text: Option<String>,
    pub help_text_warning: Option<String>,
    pub help_link: Option<&'static str>,
    pub unit: Option<&'static str>,
    pub placeholder: Option<&'static str>,
    pub kind: FieldType,
    pub value_kind: ValueKind,
    pub privacy: Privacy,
    pub advanced: bool,
    pub select_options: Vec<SelectOption>,
    /// The provider action that lists the options instead (upstream's
    /// `SelectOptionsProviderAction`, e.g. `newznabCategories`).
    pub select_options_provider_action: Option<&'static str>,
    /// The value a new provider starts with.
    pub default: serde_json::Value,
    /// Radarr's `Section`: which part of a metadata consumer's form the
    /// field is in (`metadata`, `image`).
    pub section: Option<&'static str>,
}

impl FieldDefinition {
    /// A visible, non-advanced field with no help text or options.
    #[must_use]
    pub fn new(
        name: &'static str,
        label: &str,
        kind: FieldType,
        value_kind: ValueKind,
        default: serde_json::Value,
    ) -> Self {
        Self {
            name,
            label: label.to_owned(),
            help_text: None,
            help_text_warning: None,
            help_link: None,
            unit: None,
            placeholder: None,
            kind,
            value_kind,
            privacy: Privacy::Normal,
            advanced: false,
            select_options: Vec::new(),
            select_options_provider_action: None,
            default,
            section: None,
        }
    }

    #[must_use]
    pub fn with_section(mut self, section: &'static str) -> Self {
        self.section = Some(section);
        self
    }

    #[must_use]
    pub fn with_help_text(mut self, help_text: &str) -> Self {
        self.help_text = Some(help_text.to_owned());
        self
    }

    #[must_use]
    pub fn with_help_link(mut self, help_link: &'static str) -> Self {
        self.help_link = Some(help_link);
        self
    }

    #[must_use]
    pub fn with_privacy(mut self, privacy: Privacy) -> Self {
        self.privacy = privacy;
        self
    }

    #[must_use]
    pub fn with_select_options(mut self, options: Vec<SelectOption>) -> Self {
        self.select_options = options;
        self
    }

    #[must_use]
    pub fn with_options_action(mut self, action: &'static str) -> Self {
        self.select_options_provider_action = Some(action);
        self
    }

    #[must_use]
    pub fn with_unit(mut self, unit: &'static str) -> Self {
        self.unit = Some(unit);
        self
    }

    #[must_use]
    pub fn advanced(mut self) -> Self {
        self.advanced = true;
        self
    }

    /// Whether the value is a secret that goes out masked.
    #[must_use]
    pub fn is_secret(&self) -> bool {
        matches!(self.privacy, Privacy::Password | Privacy::ApiKey)
    }
}

/// Upstream's `FieldType`, serialized in camelCase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldType {
    Textbox,
    Number,
    Password,
    Checkbox,
    Select,
    Path,
    Tag,
    Url,
    /// Name/value pairs (upstream's `FieldType.KeyValueList`, e.g. webhook
    /// headers).
    KeyValueList,
}

impl FieldType {
    /// The API's spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Textbox => "textbox",
            Self::Number => "number",
            Self::Password => "password",
            Self::Checkbox => "checkbox",
            Self::Select => "select",
            Self::Path => "path",
            Self::Tag => "tag",
            Self::Url => "url",
            Self::KeyValueList => "keyValueList",
        }
    }
}

/// The type of the setting behind a field, which decides how incoming
/// values convert (upstream converts by the C# property type).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    Text,
    Integer,
    Float,
    /// `int?`: empty or unparsable is `null`.
    OptionalInteger,
    /// `double?`.
    OptionalFloat,
    Bool,
    IntegerList,
    TextList,
    /// `IEnumerable<KeyValuePair<string, string>>`: `[{"key", "value"}]`.
    KeyValueList,
}

/// Upstream's `PrivacyLevel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Privacy {
    Normal,
    Password,
    ApiKey,
    UserName,
}

impl Privacy {
    /// The API's spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Password => "password",
            Self::ApiKey => "apiKey",
            Self::UserName => "userName",
        }
    }
}

/// One option of a select field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectOption {
    pub value: i32,
    pub name: String,
    pub order: i32,
    pub hint: Option<String>,
    /// Radarr's `DividerAfter`: a line after this option in the list.
    pub divider_after: bool,
}

impl SelectOption {
    /// An option from an enum member: its name, ordered by value.
    #[must_use]
    pub fn new(value: i32, name: &str) -> Self {
        Self {
            value,
            name: name.to_owned(),
            order: value,
            hint: None,
            divider_after: false,
        }
    }

    /// An option from an enum member with upstream's `FieldOption`
    /// attribute: its label, the attribute's `order` (upstream: the source
    /// line), and the hint `(value)`.
    #[must_use]
    pub fn labelled(value: i32, name: &str, order: i32) -> Self {
        Self {
            value,
            name: name.to_owned(),
            order,
            hint: Some(format!("({value})")),
            divider_after: false,
        }
    }
}
