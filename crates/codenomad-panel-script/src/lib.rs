//! Right-panel extensions written in Luau.

pub use rune_luau::{Data, Script, Sources};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_answers_the_host() {
        let script = Script::new("probe", Sources::single("return { double = function(n) return n * 2 end }"));
        assert!(script.error().is_none(), "{:?}", script.error());
        assert_eq!(script.query("double", [Data::Integer(21)]).unwrap().as_i64(), Some(42));
    }

    #[test]
    fn a_script_has_no_way_to_files_processes_or_the_environment() {
        let script = Script::new(
            "probe",
            Sources::single(
                r#"return { reach = function()
                    local found = {}
                    for _, name in { "io", "package", "dofile", "loadfile" } do
                        if getfenv(0)[name] ~= nil then table.insert(found, name) end
                    end
                    for _, name in { "execute", "getenv", "remove", "rename", "exit", "tmpname" } do
                        if os[name] ~= nil then table.insert(found, "os." .. name) end
                    end
                    return table.concat(found, " ")
                end }"#,
            ),
        );
        assert_eq!(script.query("reach", []).unwrap(), Data::String(String::new()));
    }
}
