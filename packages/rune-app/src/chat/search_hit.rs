pub(crate) use crate::timeline::search_hit::{Landing, SearchHit};
use crate::{State, content::Part, history::Row};
use codenomad_client::search::Kind;
use rune_theme_codenomad::timeline::search::Query;

impl SearchHit {
    pub(crate) fn landing(&self, s: &State, rows: &[Row], row: &Row, steps: usize) -> Landing {
        if !super::anchors::context_visible(s, &row.role) {
            return Landing::Filtered;
        }
        if row.role == "shell" {
            return Landing::Visible(super::tools::tool_key(&row.id, &row.id), 0);
        }
        if self.part().is_none_or(|(kind, _)| kind == Kind::Text) {
            if let Some((Kind::Text, target)) = self.part()
                && row.role == "assistant"
            {
                let mut ordinal = 0usize;
                for (i, part) in row.parts.iter().enumerate() {
                    if let Part::Text(body) = part {
                        let frag = ordinal;
                        ordinal += 1;
                        if body.part_index == Some(target) {
                            if body.text.trim().is_empty() {
                                return Landing::Missing;
                            }
                            let (head, tail) =
                                super::transcript::part_window(row.display_parts().len(), steps);
                            let step = super::transcript::PART_LIMIT;
                            let reveal = if (head..tail).contains(&i) {
                                (i - step / 2) / step + 1
                            } else {
                                0
                            };
                            return Landing::Visible(format!("fragment-{}:{frag}", row.id), reveal);
                        }
                    }
                }
                return Landing::Missing;
            }
            return Landing::Visible(
                super::anchors::context(row).map_or_else(|| row.id.clone(), |(key, _)| key),
                0,
            );
        }
        let Some((index, key, steps)) = self.technical_block(row, steps) else {
            if let Some((kind, _)) = self.part() {
                let filtered = match kind {
                    Kind::Reasoning => !super::anchors::reasoning_visible(s),
                    Kind::Tool => crate::settings::window_filter_header(s)
                        .as_deref()
                        .is_some_and(|h| h.contains("tools=")),
                    _ => false,
                };
                if filtered {
                    return Landing::Filtered;
                }
            }
            return Landing::Missing;
        };
        if !super::anchors::part_visible(s, rows, row, index) {
            return Landing::Filtered;
        }
        if let Part::Tool(tool) = &row.parts[index]
            && super::tools::match_hidden_by_inputs(s, &row.id, tool, self.query(self.part()))
        {
            return Landing::Filtered;
        }
        Landing::Visible(key, steps)
    }

    #[cfg(test)]
    pub(crate) fn block(&self, row: &Row, steps: usize) -> Option<(String, usize)> {
        self.technical_block(row, steps)
            .map(|(_, key, steps)| (key, steps))
    }

    // The broker indexes the native array, including unrendered elements.
    fn technical_block(&self, row: &Row, steps: usize) -> Option<(usize, String, usize)> {
        let (kind, index) = self.part()?;
        let (i, key) = row.parts.iter().enumerate().find_map(|(i, p)| match p {
            Part::Tool(tool) if kind == Kind::Tool && tool.part_index == Some(index) => {
                Some((i, super::tools::tool_key(&row.id, &tool.id)))
            }
            Part::Reasoning(part)
                if kind == Kind::Reasoning && part.part_index == Some(index) && part.visible() =>
            {
                Some((i, super::reasoning::block_key(&row.id, part.ordinal)))
            }
            _ => None,
        })?;
        let (head, tail) = super::transcript::part_window(row.display_parts().len(), steps);
        let step = super::transcript::PART_LIMIT;
        Some((
            i,
            key,
            if (head..tail).contains(&i) {
                (i - step / 2) / step + 1
            } else {
                0
            },
        ))
    }
}

pub(super) fn query<'a>(
    s: &'a State,
    message: &str,
    kind: Kind,
    index: Option<usize>,
) -> Option<Query<'a>> {
    s.transcript_display
        .search_highlight
        .as_ref()
        .filter(|hit| hit.message == message)
        .map(|hit| hit.query(index.map(|part| (kind, part))))
}

pub(super) fn shell_query<'a>(s: &'a State, message: &str) -> Option<Query<'a>> {
    s.transcript_display
        .search_highlight
        .as_ref()
        .filter(|hit| hit.message == message)
        .map(|hit| Query {
            terms: hit.terms(),
            ranked: hit.ranked(),
            active: true,
            claimed: None,
        })
}
