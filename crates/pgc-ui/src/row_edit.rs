//! Editing one row of a result set (D-076), the parts without the UI: which table a
//! result comes from, the columns that can be edited, the `UPDATE` and the `SELECT`
//! that reads the row back, and the escaped form of values with line breaks.

use pgc_core::quote::{quote_ident, quote_qualified};
use pgc_db::{Column, Value};

/// The table every column of a result comes from: its OID when all columns carry the
/// same table OID (a column with OID 0 is an expression), `None` otherwise.
pub fn source_table(columns: &[Column]) -> Option<u32> {
    let first = columns.first()?.table_oid;
    (first != 0
        && columns
            .iter()
            .all(|c| c.table_oid == first && c.column_id > 0))
    .then_some(first)
}

/// A result column as the dialog shows and the statements use it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    /// Type as shown (with its modifier, e.g. `character varying(20)`).
    pub type_name: String,
    /// Type values are cast to (without the modifier).
    pub base_type: String,
    /// Generated, identity `ALWAYS`, or a second copy of a column already in the
    /// result: shown, not edited.
    pub read_only: bool,
}

/// What the edit of a result's rows needs, read once per result set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditSource {
    pub schema: String,
    pub table: String,
    /// One per result column, in the result's order.
    pub fields: Vec<Field>,
    /// Result columns of the primary key.
    pub key: Vec<usize>,
}

/// Rows of `sql/row_edit/*/table.sql`: schema, table_name, attnum, name, type,
/// base_type, read_only, pk.
pub fn prepare(rows: &[Vec<String>], columns: &[Column]) -> Result<EditSource, String> {
    let Some(first) = rows.first() else {
        return Err(
            "Only rows of a table can be edited (this result comes from a view or \
                    another relation)."
                .to_owned(),
        );
    };
    if first.len() < 8 {
        return Err("Unexpected answer of the table query".to_owned());
    }
    let (schema, table) = (first[0].clone(), first[1].clone());
    let quoted = quote_qualified(&[&schema, &table]);
    let mut fields = Vec::with_capacity(columns.len());
    let mut seen = Vec::new();
    for c in columns {
        let attnum = c.column_id.to_string();
        let Some(r) = rows.iter().find(|r| r[2] == attnum) else {
            return Err(format!(
                "Column \"{}\" is not in {quoted} any more.\nRun the query again.",
                c.name
            ));
        };
        let copy = seen.contains(&c.column_id);
        seen.push(c.column_id);
        fields.push(Field {
            name: r[3].clone(),
            type_name: r[4].clone(),
            base_type: r[5].clone(),
            read_only: r[6] == "true" || copy,
        });
    }
    let pk: Vec<&Vec<String>> = rows.iter().filter(|r| r[7] == "true").collect();
    if pk.is_empty() {
        return Err(format!(
            "{quoted} has no primary key: its rows cannot be edited."
        ));
    }
    let mut key = Vec::with_capacity(pk.len());
    for r in pk {
        match columns.iter().position(|c| c.column_id.to_string() == r[2]) {
            Some(i) => key.push(i),
            None => {
                return Err(format!(
                    "The primary key column {} is not in the result: the row cannot be \
                     found again.",
                    quote_ident(&r[3])
                ));
            }
        }
    }
    Ok(EditSource {
        schema,
        table,
        fields,
        key,
    })
}

/// The statements of one edit, values as text bind parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statements {
    pub update: String,
    pub update_params: Vec<Option<String>>,
    pub select: String,
    pub select_params: Vec<Option<String>>,
}

/// `UPDATE` of the changed columns by the original key, `SELECT` of every result
/// column as text by the key as it is after the update. `None` when nothing changed.
pub fn statements(src: &EditSource, original: &[Value], new: &[Value]) -> Option<Statements> {
    let table = quote_qualified(&[&src.schema, &src.table]);
    let text = |v: &Value| v.as_deref().map(str::to_owned);
    let cast = |n: usize, f: &Field| format!("${n}::text::{}", f.base_type);
    let mut sets = Vec::new();
    let mut update_params = Vec::new();
    for (i, f) in src.fields.iter().enumerate() {
        if f.read_only || new.get(i) == original.get(i) {
            continue;
        }
        update_params.push(new.get(i).and_then(text));
        sets.push(format!(
            "{} = {}",
            quote_ident(&f.name),
            cast(update_params.len(), f)
        ));
    }
    if sets.is_empty() {
        return None;
    }
    let mut wheres = Vec::new();
    for &k in &src.key {
        let f = &src.fields[k];
        update_params.push(original.get(k).and_then(text));
        wheres.push(format!(
            "{} = {}",
            quote_ident(&f.name),
            cast(update_params.len(), f)
        ));
    }
    let update = format!(
        "UPDATE {table} SET {} WHERE {}",
        sets.join(", "),
        wheres.join(" AND ")
    );
    let list: Vec<String> = src
        .fields
        .iter()
        .map(|f| format!("{}::text", quote_ident(&f.name)))
        .collect();
    let mut select_params = Vec::new();
    let mut keys = Vec::new();
    for &k in &src.key {
        let f = &src.fields[k];
        select_params.push(new.get(k).and_then(text));
        keys.push(format!(
            "{} = {}",
            quote_ident(&f.name),
            cast(select_params.len(), f)
        ));
    }
    let select = format!(
        "SELECT {} FROM {table} WHERE {}",
        list.join(", "),
        keys.join(" AND ")
    );
    Some(Statements {
        update,
        update_params,
        select,
        select_params,
    })
}

/// A value is shown escaped in its one-line field when it has line breaks or tabs.
pub fn needs_escape(value: &str) -> bool {
    value.contains(['\n', '\r', '\t'])
}

/// `\` → `\\`, line feed → `\n`, carriage return → `\r`, tab → `\t`.
pub fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

/// The reverse of [`escape`]; another character after `\` keeps the backslash.
pub fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, table_oid: u32, column_id: i16) -> Column {
        Column {
            name: name.to_owned(),
            type_oid: 25,
            table_oid,
            column_id,
        }
    }

    fn row(attnum: i16, name: &str, ty: &str, read_only: bool, pk: bool) -> Vec<String> {
        let base = ty.split('(').next().unwrap_or(ty).to_owned();
        vec![
            "sales".to_owned(),
            "Order Lines".to_owned(),
            attnum.to_string(),
            name.to_owned(),
            ty.to_owned(),
            base,
            read_only.to_string(),
            pk.to_string(),
        ]
    }

    fn v(s: &str) -> Value {
        Some(s.into())
    }

    #[test]
    fn only_one_table_is_a_source() {
        assert_eq!(source_table(&[col("a", 7, 1), col("b", 7, 2)]), Some(7));
        // an expression, another table, no columns
        assert_eq!(source_table(&[col("a", 7, 1), col("now", 0, 0)]), None);
        assert_eq!(source_table(&[col("a", 7, 1), col("b", 8, 1)]), None);
        assert_eq!(source_table(&[]), None);
    }

    fn table() -> Vec<Vec<String>> {
        vec![
            row(1, "order_id", "integer", false, true),
            row(2, "line", "smallint", false, true),
            row(3, "note", "character varying(20)", false, false),
            row(4, "total", "numeric", true, false),
        ]
    }

    #[test]
    fn prepare_needs_the_whole_key() {
        let cols = [col("line", 7, 2), col("note", 7, 3), col("order_id", 7, 1)];
        let src = prepare(&table(), &cols).unwrap();
        assert_eq!(src.key, vec![2, 0]);
        assert_eq!(src.fields[1].type_name, "character varying(20)");
        assert_eq!(src.fields[1].base_type, "character varying");
        // a key column missing from the result
        let e = prepare(&table(), &[col("order_id", 7, 1), col("note", 7, 3)]).unwrap_err();
        assert!(e.contains("line"), "{e}");
        // no primary key
        let rows: Vec<_> = table()
            .into_iter()
            .map(|mut r| {
                r[7] = "false".to_owned();
                r
            })
            .collect();
        let e = prepare(&rows, &cols).unwrap_err();
        assert!(
            e.contains("sales.\"Order Lines\" has no primary key"),
            "{e}"
        );
        // not a table (the query found nothing)
        assert!(prepare(&[], &cols).is_err());
    }

    #[test]
    fn a_second_copy_of_a_column_is_read_only() {
        let cols = [
            col("order_id", 7, 1),
            col("line", 7, 2),
            col("order_id", 7, 1),
        ];
        let src = prepare(&table(), &cols).unwrap();
        assert!(!src.fields[0].read_only);
        assert!(src.fields[2].read_only);
    }

    #[test]
    fn update_sets_the_changed_columns_only() {
        let cols = [
            col("order_id", 7, 1),
            col("line", 7, 2),
            col("note", 7, 3),
            col("total", 7, 4),
        ];
        let src = prepare(&table(), &cols).unwrap();
        let old = vec![v("5"), v("1"), v("a"), v("10")];
        assert_eq!(statements(&src, &old, &old), None);
        // the read-only total is never set
        let new = vec![v("5"), v("2"), None, v("99")];
        let s = statements(&src, &old, &new).unwrap();
        assert_eq!(
            s.update,
            "UPDATE sales.\"Order Lines\" SET line = $1::text::smallint, \
             note = $2::text::character varying \
             WHERE order_id = $3::text::integer AND line = $4::text::smallint"
        );
        assert_eq!(
            s.update_params,
            vec![Some("2".into()), None, Some("5".into()), Some("1".into())]
        );
        // read back by the new key
        assert_eq!(
            s.select,
            "SELECT order_id::text, line::text, note::text, total::text \
             FROM sales.\"Order Lines\" \
             WHERE order_id = $1::text::integer AND line = $2::text::smallint"
        );
        assert_eq!(s.select_params, vec![Some("5".into()), Some("2".into())]);
    }

    #[test]
    fn escaping_round_trips() {
        for s in ["a\nb", "C:\\temp\\n", "x\r\n\ty", "\\", "plain"] {
            assert_eq!(unescape(&escape(s)), s);
        }
        assert_eq!(escape("a\nb\\c"), "a\\nb\\\\c");
        assert_eq!(unescape("a\\qb\\"), "a\\qb\\");
        assert!(needs_escape("a\tb"));
        assert!(!needs_escape("a\\nb"));
    }
}
