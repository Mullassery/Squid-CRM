//! Ordering terms of a list, and the values that in-memory filters compare.
//!
//! PostgreSQL orders the lists (`squid_crm_db::listing`), so that a page does
//! not depend on reading every record first.

use chrono::{DateTime, Utc};
use squid_crm_db::listing::ListOrder;

#[derive(Debug, Clone, PartialEq)]
pub enum SortValue {
    Text(String),
    Number(f64),
    Bool(bool),
    Time(DateTime<Utc>),
}

#[derive(Debug, Clone)]
pub struct SortTerm {
    pub field: String,
    pub descending: bool,
    pub nulls_first: bool,
}

impl SortTerm {
    pub fn parse(field: &str, direction: &str) -> Option<Self> {
        let (descending, nulls_first) = match direction {
            "AscNullsFirst" => (false, true),
            "AscNullsLast" => (false, false),
            "DescNullsFirst" => (true, true),
            "DescNullsLast" => (true, false),
            _ => return None,
        };
        Some(Self {
            field: field.to_string(),
            descending,
            nulls_first,
        })
    }
}

impl From<SortTerm> for ListOrder {
    fn from(term: SortTerm) -> Self {
        Self {
            field: term.field,
            descending: term.descending,
            nulls_first: term.nulls_first,
        }
    }
}
