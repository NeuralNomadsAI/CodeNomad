#[derive(Clone, Copy)]
enum FoldDirectionLabel {
    Above,
    Below,
    Hidden,
}

fn russian_plural(count: u32, one: &str, few: &str, many: &str) -> String {
    let mod100 = count % 100;
    let mod10 = count % 10;
    let template = if (11..=14).contains(&mod100) {
        many
    } else if mod10 == 1 {
        one
    } else if (2..=4).contains(&mod10) {
        few
    } else {
        many
    };
    template.replace("{count}", &count.to_string())
}

fn fold_direction_label(locale: &str, kind: FoldDirectionLabel, count: u32) -> String {
    let singular = count == 1;
    match (locale, kind) {
        ("fr", FoldDirectionLabel::Above) if singular => {
            format!("Afficher {count} ligne au-dessus")
        }
        ("fr", FoldDirectionLabel::Above) => format!("Afficher {count} lignes au-dessus"),
        ("fr", FoldDirectionLabel::Below) if singular => {
            format!("Afficher {count} ligne en dessous")
        }
        ("fr", FoldDirectionLabel::Below) => format!("Afficher {count} lignes en dessous"),
        ("fr", FoldDirectionLabel::Hidden) if singular => {
            format!("Afficher {count} ligne masquée")
        }
        ("fr", FoldDirectionLabel::Hidden) => format!("Afficher {count} lignes masquées"),

        ("de", FoldDirectionLabel::Above) if singular => {
            format!("{count} weitere Zeile darüber anzeigen")
        }
        ("de", FoldDirectionLabel::Above) => format!("{count} weitere Zeilen darüber anzeigen"),
        ("de", FoldDirectionLabel::Below) if singular => {
            format!("{count} weitere Zeile darunter anzeigen")
        }
        ("de", FoldDirectionLabel::Below) => format!("{count} weitere Zeilen darunter anzeigen"),
        ("de", FoldDirectionLabel::Hidden) if singular => {
            format!("{count} ausgeblendete Zeile anzeigen")
        }
        ("de", FoldDirectionLabel::Hidden) => format!("{count} ausgeblendete Zeilen anzeigen"),

        ("es", FoldDirectionLabel::Above) if singular => {
            format!("Mostrar {count} línea más arriba")
        }
        ("es", FoldDirectionLabel::Above) => format!("Mostrar {count} líneas más arriba"),
        ("es", FoldDirectionLabel::Below) if singular => {
            format!("Mostrar {count} línea más abajo")
        }
        ("es", FoldDirectionLabel::Below) => format!("Mostrar {count} líneas más abajo"),
        ("es", FoldDirectionLabel::Hidden) if singular => {
            format!("Mostrar {count} línea oculta")
        }
        ("es", FoldDirectionLabel::Hidden) => format!("Mostrar {count} líneas ocultas"),

        ("pt-BR", FoldDirectionLabel::Above) if singular => "Mostrar mais 1 linha acima".into(),
        ("pt-BR", FoldDirectionLabel::Above) => format!("Mostrar mais {count} linhas acima"),
        ("pt-BR", FoldDirectionLabel::Below) if singular => "Mostrar mais 1 linha abaixo".into(),
        ("pt-BR", FoldDirectionLabel::Below) => format!("Mostrar mais {count} linhas abaixo"),
        ("pt-BR", FoldDirectionLabel::Hidden) if singular => "Mostrar 1 linha oculta".into(),
        ("pt-BR", FoldDirectionLabel::Hidden) => format!("Mostrar {count} linhas ocultas"),

        ("he", FoldDirectionLabel::Above) if singular => "הצג עוד שורה אחת למעלה".to_owned(),
        ("he", FoldDirectionLabel::Above) => format!("הצג עוד {count} שורות למעלה"),
        ("he", FoldDirectionLabel::Below) if singular => "הצג עוד שורה אחת למטה".to_owned(),
        ("he", FoldDirectionLabel::Below) => format!("הצג עוד {count} שורות למטה"),
        ("he", FoldDirectionLabel::Hidden) if singular => "הצג שורה מוסתרת אחת".to_owned(),
        ("he", FoldDirectionLabel::Hidden) => format!("הצג {count} שורות מוסתרות"),

        ("ja", FoldDirectionLabel::Above) => format!("上にさらに{count}行表示"),
        ("ja", FoldDirectionLabel::Below) => format!("下にさらに{count}行表示"),
        ("ja", FoldDirectionLabel::Hidden) => format!("隠れた{count}行を表示"),

        ("ne", FoldDirectionLabel::Above) if singular => {
            format!("माथि थप {count} लाइन देखाउनुहोस्")
        }
        ("ne", FoldDirectionLabel::Above) => format!("माथि थप {count} लाइनहरू देखाउनुहोस्"),
        ("ne", FoldDirectionLabel::Below) if singular => {
            format!("तल थप {count} लाइन देखाउनुहोस्")
        }
        ("ne", FoldDirectionLabel::Below) => format!("तल थप {count} लाइनहरू देखाउनुहोस्"),
        ("ne", FoldDirectionLabel::Hidden) if singular => {
            format!("लुकेको {count} लाइन देखाउनुहोस्")
        }
        ("ne", FoldDirectionLabel::Hidden) => format!("लुकेका {count} लाइनहरू देखाउनुहोस्"),

        ("ru", FoldDirectionLabel::Above) => russian_plural(
            count,
            "Показать ещё {count} строку выше",
            "Показать ещё {count} строки выше",
            "Показать ещё {count} строк выше",
        ),
        ("ru", FoldDirectionLabel::Below) => russian_plural(
            count,
            "Показать ещё {count} строку ниже",
            "Показать ещё {count} строки ниже",
            "Показать ещё {count} строк ниже",
        ),
        ("ru", FoldDirectionLabel::Hidden) => russian_plural(
            count,
            "Показать {count} скрытую строку",
            "Показать {count} скрытые строки",
            "Показать {count} скрытых строк",
        ),

        ("tr", FoldDirectionLabel::Above) => format!("Yukarıda {count} satır daha göster"),
        ("tr", FoldDirectionLabel::Below) => format!("Aşağıda {count} satır daha göster"),
        ("tr", FoldDirectionLabel::Hidden) => format!("{count} gizli satırı göster"),

        ("zh-Hans", FoldDirectionLabel::Above) => format!("向上展开 {count} 行"),
        ("zh-Hans", FoldDirectionLabel::Below) => format!("向下展开 {count} 行"),
        ("zh-Hans", FoldDirectionLabel::Hidden) => format!("显示 {count} 行隐藏内容"),

        (_, FoldDirectionLabel::Above) if singular => format!("Show {count} more line above"),
        (_, FoldDirectionLabel::Above) => format!("Show {count} more lines above"),
        (_, FoldDirectionLabel::Below) if singular => format!("Show {count} more line below"),
        (_, FoldDirectionLabel::Below) => format!("Show {count} more lines below"),
        (_, FoldDirectionLabel::Hidden) if singular => format!("Show {count} hidden line"),
        (_, FoldDirectionLabel::Hidden) => format!("Show {count} hidden lines"),
    }
}

pub(crate) fn diff_labels(
    locale: &'static str,
) -> impl Fn(rune_kit::diff::DiffLabel<'_>) -> Option<String> + 'static {
    use rune_kit::diff::DiffLabel;
    move |label| {
        let format_lines = |count: u32| {
            let key = if count == 1 {
                "messagePart.pastedText.lines.one"
            } else {
                "messagePart.pastedText.lines.other"
            };
            crate::catalogue::format(locale, key, &[("count", &count.to_string())])
        };
        match label {
            DiffLabel::List => {
                crate::catalogue::message(locale, "toolCall.diff.label").map(str::to_owned)
            }
            DiffLabel::CommentLine => {
                crate::catalogue::message(locale, "instanceShell.gitChanges.actions.insertContext")
                    .map(str::to_owned)
            }
            DiffLabel::UnchangedLines(count) | DiffLabel::UnmodifiedLines(count) => {
                Some(format_lines(count))
            }
            DiffLabel::UnchangedLinesBefore { count, header } => {
                let lines = format_lines(count);
                Some(if header.is_empty() {
                    lines
                } else {
                    format!("{lines} · {header}")
                })
            }
            DiffLabel::ShowMoreLinesAbove(count) => Some(fold_direction_label(
                locale,
                FoldDirectionLabel::Above,
                count,
            )),
            DiffLabel::ShowMoreLinesBelow(count) => Some(fold_direction_label(
                locale,
                FoldDirectionLabel::Below,
                count,
            )),
            DiffLabel::ShowHiddenLines(count) => Some(fold_direction_label(
                locale,
                FoldDirectionLabel::Hidden,
                count,
            )),
            DiffLabel::ShowAllLines(_) => {
                crate::catalogue::message(locale, "messageBlock.hiddenText.showAll")
                    .map(str::to_owned)
            }
            DiffLabel::ExpandFile => {
                crate::catalogue::message(locale, "sessionList.expand.expandTitle")
                    .map(str::to_owned)
            }
            DiffLabel::CollapseFile => {
                crate::catalogue::message(locale, "sessionList.expand.collapseTitle")
                    .map(str::to_owned)
            }
            DiffLabel::BinaryFile => {
                crate::catalogue::message(locale, "instanceShell.gitChanges.binaryViewer")
                    .map(str::to_owned)
            }
            _ => None,
        }
    }
}
