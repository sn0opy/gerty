use std::fmt::Write;

pub const CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

#[derive(Default)]
pub struct Exposition(String);

pub struct Family<'a> {
    out: &'a mut String,
    name: &'a str,
}

impl Exposition {
    pub fn gauge<'a>(&'a mut self, name: &'a str, help: &str) -> Family<'a> {
        self.family(name, "gauge", help)
    }

    pub fn counter<'a>(&'a mut self, name: &'a str, help: &str) -> Family<'a> {
        self.family(name, "counter", help)
    }

    fn family<'a>(&'a mut self, name: &'a str, kind: &str, help: &str) -> Family<'a> {
        let _ = writeln!(self.0, "# HELP {name} {help}\n# TYPE {name} {kind}");
        Family {
            out: &mut self.0,
            name,
        }
    }

    pub fn finish(self) -> String {
        self.0
    }
}

impl Family<'_> {
    pub fn sample(&mut self, labels: &[(&str, &str)], value: f64) -> &mut Self {
        self.out.push_str(self.name);
        for (i, (label, text)) in labels.iter().enumerate() {
            self.out.push(if i == 0 { '{' } else { ',' });
            let _ = write!(self.out, "{label}=\"{}\"", escape(text));
            if i == labels.len() - 1 {
                self.out.push('}');
            }
        }
        let _ = writeln!(self.out, " {value}");
        self
    }

    pub fn value(&mut self, value: f64) -> &mut Self {
        self.sample(&[], value)
    }
}

fn escape(text: &str) -> String {
    text.replace('\\', r"\\")
        .replace('"', "\\\"")
        .replace('\n', r"\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_families_with_escaped_labels() {
        let mut m = Exposition::default();
        m.gauge("up", "Whether it runs.").value(1.0);
        m.counter("queries_total", "Queries.")
            .sample(&[("outcome", "blocked")], 3.0)
            .sample(&[("a", "say \"hi\"\n"), ("b", r"c:\")], 0.5);
        assert_eq!(
            m.finish(),
            "# HELP up Whether it runs.\n# TYPE up gauge\nup 1\n\
             # HELP queries_total Queries.\n# TYPE queries_total counter\n\
             queries_total{outcome=\"blocked\"} 3\n\
             queries_total{a=\"say \\\"hi\\\"\\n\",b=\"c:\\\\\"} 0.5\n"
        );
    }
}
