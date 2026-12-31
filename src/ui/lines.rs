//! A data file laid out as one line per value, so huge files stay fast.
use crate::archive::Guid;
use crate::ebx::{Ebx, Value};

const LINE_LIMIT: usize = 400_000;

#[derive(Clone)]
pub enum Target {
    /// Another line of this file.
    Line(usize),
    File(Guid),
}

pub struct Line {
    pub depth: usize,
    pub name: String,
    pub text: String,
    pub target: Option<Target>,
}

pub fn lay_out(ebx: &Ebx, resolve: &dyn Fn(&Guid) -> Option<String>) -> Vec<Line> {
    let mut maker = Maker { ebx, resolve, lines: Vec::new() };
    let mut starts = Vec::new();
    for index in 0..ebx.len() {
        starts.push(maker.lines.len());
        if maker.lines.len() > LINE_LIMIT {
            maker.push(0, "Too long to show in full; export it instead".to_owned(), String::new(), None);
            break;
        }
        maker.push(0, ebx.object_name(index), String::new(), None);
        for (name, value) in ebx.object(index).fields {
            if !value.is_empty() {
                maker.value(1, name, &value);
            }
        }
    }
    // object numbers become line numbers now that every start is known
    for line in &mut maker.lines {
        if let Some(Target::Line(to)) = &mut line.target {
            *to = starts.get(*to).copied().unwrap_or(0);
        }
    }
    maker.lines
}

struct Maker<'a> {
    ebx: &'a Ebx,
    resolve: &'a dyn Fn(&Guid) -> Option<String>,
    lines: Vec<Line>,
}

impl Maker<'_> {
    fn push(&mut self, depth: usize, name: String, text: String, target: Option<Target>) {
        self.lines.push(Line { depth, name, text, target });
    }

    fn value(&mut self, depth: usize, name: String, value: &Value) {
        match value {
            Value::Struct(rows) if !rows.is_empty() => {
                self.push(depth, name, String::new(), None);
                for (name, value) in rows {
                    self.value(depth + 1, name.clone(), value);
                }
            }
            Value::List(rows) if !rows.iter().all(|v| matches!(v, Value::Float(_))) => {
                self.push(depth, name, format!("{} items", rows.len()), None);
                for (i, value) in rows.iter().enumerate() {
                    self.value(depth + 1, format!("[{i}]"), value);
                }
            }
            _ => {
                let target = match value {
                    Value::Object(index) => Some(Target::Line(*index)),
                    Value::Import(file, _) if (self.resolve)(file).is_some() => Some(Target::File(*file)),
                    _ => None,
                };
                self.push(depth, name, self.ebx.show(value, self.resolve), target);
            }
        }
    }
}
