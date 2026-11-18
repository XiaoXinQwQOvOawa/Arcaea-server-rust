//! Query/Sql builders, ported from core/sql.py (Query, Sql classes).
//! Used mainly by the admin API for dynamic single-table queries.

use serde_json::Value;

use crate::error::{ArcError, ArcResult};

/// A bound SQL parameter (typed so LIMIT/OFFSET work with prepared statements).
#[derive(Debug, Clone)]
pub enum Param {
    Str(String),
    Int(i64),
}

#[derive(Debug, Clone, Default)]
pub struct SortSpec {
    pub column: String,
    pub order: String, // ASC | DESC
}

#[derive(Debug, Clone)]
pub struct Query {
    /// columns allowed for exact-match query; None = unrestricted
    pub query_able: Option<Vec<String>>,
    pub fuzzy_query_able: Option<Vec<String>>,
    pub sort_able: Option<Vec<String>>,

    pub limit: i64, // -1 = no limit
    pub offset: i64,
    pub query: Vec<(String, QueryValue)>,
    pub fuzzy_query: Vec<(String, String)>,
    pub sort: Vec<SortSpec>,
}

#[derive(Debug, Clone)]
pub enum QueryValue {
    Single(String),
    List(Vec<String>),
}

impl Default for Query {
    fn default() -> Self {
        Self {
            query_able: None,
            fuzzy_query_able: None,
            sort_able: None,
            // Python `Query` defaults to limit = -1 (unbounded); 0 would make
            // every caller that omits `limit` select zero rows.
            limit: -1,
            offset: 0,
            query: Vec::new(),
            fuzzy_query: Vec::new(),
            sort: Vec::new(),
        }
    }
}

impl Query {
    pub fn new(
        query_able: Option<Vec<&str>>,
        fuzzy_query_able: Option<Vec<&str>>,
        sort_able: Option<Vec<&str>>,
    ) -> Self {
        Self {
            query_able: query_able.map(|v| v.iter().map(|s| s.to_string()).collect()),
            fuzzy_query_able: fuzzy_query_able.map(|v| v.iter().map(|s| s.to_string()).collect()),
            sort_able: sort_able.map(|v| v.iter().map(|s| s.to_string()).collect()),
            ..Default::default()
        }
    }

    /// Fill from a JSON dict with keys limit/offset/query/fuzzy_query/sort
    /// (Query.from_dict). Raises InputError-equivalents with api codes.
    pub fn from_dict(mut self, d: &Value) -> ArcResult<Self> {
        if let Some(v) = d.get("limit") {
            self.limit = v
                .as_i64()
                .ok_or_else(|| ArcError::input("limit must be int").api(-101))?;
        }
        if let Some(v) = d.get("offset") {
            self.offset = v
                .as_i64()
                .ok_or_else(|| ArcError::input("offset must be int").api(-101))?;
        }
        if let Some(v) = d.get("query") {
            self.query_append(v)?;
        }
        if let Some(v) = d.get("fuzzy_query") {
            self.fuzzy_query_append(v)?;
        }
        if let Some(v) = d.get("sort") {
            self.set_sort(v)?;
        }
        Ok(self)
    }

    pub fn query_append(&mut self, v: &Value) -> ArcResult<()> {
        let obj = v
            .as_object()
            .ok_or_else(|| ArcError::input("query must be dict").api(-101))?;
        if !obj.is_empty() {
            if let Some(able) = &self.query_able {
                for k in obj.keys() {
                    if !able.iter().any(|a| a == k) {
                        return Err(ArcError::input("invalid query parameter").api(-102));
                    }
                }
            }
            for (k, v) in obj {
                let val = if let Some(arr) = v.as_array() {
                    QueryValue::List(
                        arr.iter()
                            .map(json_to_string)
                            .collect::<Result<Vec<_>, _>>()?,
                    )
                } else {
                    QueryValue::Single(json_to_string(v)?)
                };
                self.query.push((k.clone(), val));
            }
        }
        Ok(())
    }

    pub fn fuzzy_query_append(&mut self, v: &Value) -> ArcResult<()> {
        let obj = v
            .as_object()
            .ok_or_else(|| ArcError::input("fuzzy_query must be dict").api(-101))?;
        if !obj.is_empty() {
            if let Some(able) = &self.fuzzy_query_able {
                for k in obj.keys() {
                    if !able.iter().any(|a| a == k) {
                        return Err(ArcError::input("invalid query parameter").api(-102));
                    }
                }
            }
            for (k, v) in obj {
                self.fuzzy_query.push((k.clone(), json_to_string(v)?));
            }
        }
        Ok(())
    }

    fn set_sort(&mut self, v: &Value) -> ArcResult<()> {
        let arr = v
            .as_array()
            .ok_or_else(|| ArcError::input("sort must be list").api(-101))?;
        if !arr.is_empty() {
            for x in arr {
                let obj = x
                    .as_object()
                    .ok_or_else(|| ArcError::input("sort item must be dict").api(-101))?;
                let column = obj
                    .get("column")
                    .and_then(|c| c.as_str())
                    .ok_or_else(|| ArcError::input("invalid sort parameter").api(-103))?;
                if let Some(able) = &self.sort_able {
                    if !able.iter().any(|a| a == column) {
                        return Err(ArcError::input("invalid sort parameter").api(-103));
                    }
                }
                let order = obj
                    .get("order")
                    .map(|o| {
                        let s = o.as_str().unwrap_or("");
                        if s != "ASC" && s != "DESC" {
                            Err(ArcError::input("invalid sort order").api(-104))
                        } else {
                            Ok(s.to_string())
                        }
                    })
                    .transpose()?
                    .unwrap_or_else(|| "ASC".to_string());
                self.sort.push(SortSpec {
                    column: column.to_string(),
                    order,
                });
            }
        }
        Ok(())
    }

    /// Build WHERE clause fragment (shared by select/update/delete).
    fn build_where(&self, params: &mut Vec<Param>) -> String {
        let mut where_key: Vec<String> = Vec::new();
        for (k, v) in &self.query {
            match v {
                QueryValue::Single(s) => {
                    where_key.push(format!("{k} = ?"));
                    params.push(Param::Str(s.clone()));
                }
                QueryValue::List(list) => {
                    let placeholders = vec!["?"; list.len()].join(",");
                    where_key.push(format!("{k} in ({placeholders})"));
                    for s in list {
                        params.push(Param::Str(s.clone()));
                    }
                }
            }
        }
        for (k, v) in &self.fuzzy_query {
            where_key.push(format!("{k} like ?"));
            params.push(Param::Str(format!("%{v}%")));
        }
        if where_key.is_empty() {
            String::new()
        } else {
            format!(" where {}", where_key.join(" and "))
        }
    }

    /// Sql.get_select_sql -> (sql, params)
    pub fn select_sql(&self, table: &str, target_columns: Option<&[&str]>) -> (String, Vec<Param>) {
        let mut params = Vec::new();
        let mut sql = match target_columns {
            Some(cols) if !cols.is_empty() => format!("select {} from {table}", cols.join(", ")),
            _ => format!("select * from {table}"),
        };
        sql.push_str(&self.build_where(&mut params));
        if !self.sort.is_empty() {
            let order: Vec<String> = self
                .sort
                .iter()
                .map(|s| format!("{} {}", s.column, s.order))
                .collect();
            sql.push_str(&format!(" order by {}", order.join(", ")));
        }
        if self.limit >= 0 {
            sql.push_str(" limit ? offset ?");
            params.push(Param::Int(self.limit));
            params.push(Param::Int(self.offset));
        }
        (sql, params)
    }

    pub fn update_sql(&self, table: &str, d: &[(String, String)]) -> Option<(String, Vec<Param>)> {
        if d.is_empty() {
            return None;
        }
        let mut params: Vec<Param> = d.iter().map(|(_, v)| Param::Str(v.clone())).collect();
        let mut sql = format!(
            "update {table} set {}",
            d.iter()
                .map(|(k, _)| format!("{k} = ?"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        sql.push_str(&self.build_where(&mut params));
        Some((sql, params))
    }

    pub fn delete_sql(&self, table: &str) -> (String, Vec<Param>) {
        let mut params = Vec::new();
        let mut sql = format!("delete from {table}");
        sql.push_str(&self.build_where(&mut params));
        (sql, params)
    }
}

fn json_to_string(v: &Value) -> ArcResult<String> {
    Ok(match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => {
            if *b {
                "1".into()
            } else {
                "0".into()
            }
        }
        _ => return Err(ArcError::input("unsupported value type").api(-101)),
    })
}
