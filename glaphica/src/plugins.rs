use std::{collections::BTreeMap, fmt::Write};

pub const MAX_MODULES: usize = 128;
pub const MAX_SOURCE_BYTES: usize = 1024 * 1024;

// Encode source as data, not as a function body: comments, quotes and even a
// syntax error in one module must not change how the enclosing chunk parses.
fn quote(out: &mut String, text: &str) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' | '\\' => {
                out.push('\\');
                out.push(ch);
            }
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c.is_ascii_control() => write!(out, "\\x{:02x}", c as u8).unwrap(),
            c => out.push(c),
        }
    }
    out.push('"');
}

pub fn bundle(main: &str, modules: &BTreeMap<String, String>) -> Result<String, String> {
    if modules.is_empty() {
        return Ok(main.to_owned());
    }
    if modules.len() > MAX_MODULES {
        return Err(format!("workspace scripts exceed {MAX_MODULES} modules"));
    }
    let bytes = modules.iter().fold(main.len(), |n, (name, source)| {
        n.saturating_add(name.len()).saturating_add(source.len())
    });
    if bytes > MAX_SOURCE_BYTES {
        return Err("workspace script bundle exceeds 1 MiB".into());
    }
    let mut out = String::with_capacity(bytes + 1024);
    out.push_str("do local sources = {");
    for (name, source) in modules {
        out.push('[');
        quote(&mut out, name);
        out.push_str("]=");
        quote(&mut out, source);
        out.push(',');
    }
    out.push_str("} ");
    // Keep the entire prelude on one line so main's file/line diagnostics survive.
    for line in r#"
        local cache, stack = {}, {}
        local compile, run, fail, kind, join = load, pcall, error, type, table.concat
        function require(name)
            if kind(name) ~= 'string' then fail('require expects a module name', 2) end
            if cache[name] ~= nil then return cache[name] end
            local text = sources[name]
            if not text then fail("unknown workspace module '" .. name .. "'", 2) end
            for i = 1, #stack do
                if stack[i] == name then
                    fail('workspace module cycle: ' .. join(stack, ' -> ', i) .. ' -> ' .. name, 2)
                end
            end
            local init, why = compile(text, '@module:' .. name, 't')
            if not init then fail(why, 2) end
            stack[#stack + 1] = name
            local ok, value = run(init, name)
            stack[#stack] = nil
            if not ok then fail(value, 0) end
            if value == nil then value = true end
            cache[name], sources[name] = value, nil
            return value
        end
    end;
    "#
    .lines()
    {
        out.push_str(line.trim());
        out.push(' ');
    }
    out.push_str(main);
    Ok(out)
}
