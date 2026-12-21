use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Table {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub number: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "currentMatchId")]
    pub current_match_id: Option<String>,
}

impl std::fmt::Display for Table {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.name.is_empty() {
            write!(f, "Table {}", self.number)
        } else {
            write!(f, "{}", self.name)
        }
    }
}

impl Table {
    /// Whether `wanted`, the default table from the settings, names this
    /// table: its number (`1`) or its name as shown, case ignored.
    pub fn is_named(&self, wanted: &str) -> bool {
        let wanted = wanted.trim();
        if wanted.is_empty() {
            return false;
        }
        match wanted.parse::<i32>() {
            Ok(number) => self.number == number,
            Err(_) => self.to_string().to_lowercase() == wanted.to_lowercase(),
        }
    }

    /// The one table of `tables` that `wanted` names; none when no table
    /// or more than one fits.
    pub fn find_default<'a>(tables: &'a [Table], wanted: &str) -> Option<&'a Table> {
        let mut found = tables.iter().filter(|t| t.is_named(wanted));
        match (found.next(), found.next()) {
            (Some(table), None) => Some(table),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(number: i32, name: &str) -> Table {
        Table {
            id: format!("id{number}"),
            number,
            name: name.into(),
            ..Default::default()
        }
    }

    #[test]
    fn default_table_by_number_or_name() {
        let tables = [table(1, "Tisch 1"), table(2, ""), table(3, "Final")];
        let id = |wanted| Table::find_default(&tables, wanted).map(|t| t.id.as_str());
        assert_eq!(id("1"), Some("id1"));
        assert_eq!(id(" 2 "), Some("id2"));
        assert_eq!(id("tisch 1"), Some("id1"));
        assert_eq!(id("FINAL"), Some("id3"));
        assert_eq!(id("Table 2"), Some("id2"), "the name shown");
        assert_eq!(id("4"), None, "not in the tournament");
        assert_eq!(id(""), None);
        assert_eq!(id("Tisch"), None, "whole names only");
    }

    #[test]
    fn an_ambiguous_default_table_is_not_chosen() {
        let tables = [table(1, "Haupt"), table(2, "haupt")];
        assert!(Table::find_default(&tables, "Haupt").is_none());
    }

    #[test]
    fn display_with_name() {
        let t = Table {
            name: "Main Table".into(),
            number: 1,
            ..Default::default()
        };
        assert_eq!(t.to_string(), "Main Table");
    }

    #[test]
    fn display_without_name() {
        let t = Table {
            name: String::new(),
            number: 3,
            ..Default::default()
        };
        assert_eq!(t.to_string(), "Table 3");
    }

    #[test]
    fn reads_the_api_field_names() {
        let json = r#"{"id": "t1", "number": 2, "name": "Finals", "currentMatchId": "m1"}"#;
        let t: Table = serde_json::from_str(json).unwrap();
        assert_eq!(t.id, "t1");
        assert_eq!(t.number, 2);
        assert_eq!(t.name, "Finals");
        assert_eq!(t.current_match_id, Some("m1".into()));
    }
}
