//! The command that installs a package, as `npm-client.js` of `eslint-plugin-import-x` builds it.

/// `import-x/no-extraneous-dependencies` tells the user to run this.
///
/// @param `agent` - `npm_config_user_agent`, which every package manager sets, such as `pnpm/9.0.0`.
pub fn install_command(agent: &str, package: &str) -> String {
    match agent.split('/').next() {
        Some("deno") => format!("deno add npm:{package}"),
        Some(client @ ("yarn" | "pnpm" | "bun")) => format!("{client} add {package}"),
        _ => format!("npm i {package}"),
    }
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("npm_client");
}
