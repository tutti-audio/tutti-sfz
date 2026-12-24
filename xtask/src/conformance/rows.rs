//! One line of a list.

/// Where a clause stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Status {
    Covered,
    Unverified,
    Missing,
    Informative,
    Instrument,
    NotApplicable,
}

impl Status {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "covered" => Some(Self::Covered),
            "unverified" => Some(Self::Unverified),
            "missing" => Some(Self::Missing),
            "informative" => Some(Self::Informative),
            "instrument" => Some(Self::Instrument),
            "na-deprecated" | "na-forbidden-for-side" | "na-other-side" => {
                Some(Self::NotApplicable)
            }
            _ => None,
        }
    }

    /// Whether a test must name a clause of this status (else none may).
    pub(super) fn is_tested(self) -> bool {
        matches!(self, Self::Covered | Self::Unverified)
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Covered => "covered",
            Self::Unverified => "unverified",
            Self::Missing => "missing",
            Self::Informative => "informative",
            Self::Instrument => "instrument",
            Self::NotApplicable => "not applicable",
        }
    }
}

const KINDS: [&str; 4] = ["", "required", "recommended", "permitted"];

/// The columns of a row the check reads.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub(super) id: String,
    pub(super) status: Status,
}

/// Whether `text` can be a clause id.
pub(super) fn is_id(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._/#-".contains(&b))
}

/// A row, or what is wrong with it.
pub(super) fn parse(line: &str) -> Result<Row, String> {
    let columns: Vec<&str> = line.split('|').map(str::trim).collect();
    let [id, side, kind, section, status, paraphrase, note] = columns[..] else {
        return Err(format!("expected 7 columns, found {}", columns.len()));
    };
    if !is_id(id) {
        return Err(format!(
            "id `{id}` is empty or has a character outside a-z A-Z 0-9 . _ / # -"
        ));
    }
    if side.is_empty() || !side.bytes().all(|b| b.is_ascii_lowercase() || b == b'-') {
        return Err(format!("`{id}`: side `{side}` is not a lowercase token"));
    }
    if !KINDS.contains(&kind) {
        return Err(format!(
            "`{id}`: kind `{kind}` is not required, recommended, permitted or empty"
        ));
    }
    if section.is_empty() {
        return Err(format!("`{id}`: the section column cites nothing"));
    }
    if paraphrase.is_empty() {
        return Err(format!("`{id}`: the paraphrase is empty"));
    }
    let status = Status::parse(status).ok_or_else(|| {
        format!(
            "`{id}`: status `{status}` is not covered, unverified, missing, informative, \
             instrument or na-*"
        )
    })?;
    if note.is_empty() {
        match status {
            Status::NotApplicable => {
                return Err(format!(
                    "`{id}`: not applicable with no citation in the note column"
                ));
            }
            Status::Unverified => {
                return Err(format!(
                    "`{id}`: unverified with no reason in the note column"
                ));
            }
            Status::Informative | Status::Instrument => {
                return Err(format!(
                    "`{id}`: {} with no citation in the note column",
                    status.name()
                ));
            }
            Status::Covered | Status::Missing => {}
        }
    }
    Ok(Row {
        id: id.to_owned(),
        status,
    })
}
