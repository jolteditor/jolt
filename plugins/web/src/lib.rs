//! HTML, CSS and JSON, through the language servers of Visual Studio Code, which the npm package
//! `vscode-langservers-extracted` has as programs of their own.

wit_bindgen::generate!({ world: "language-plugin", path: "../../crates/jolt-plugins/wit" });

use jolt::plugin::host;
use serde_json::{Value, json};

const PACKAGE: &str = "vscode-langservers-extracted";
const HTML: &str = "html";
const CSS: &str = "css";
const JSON: &str = "json";

/// The schemas of files whose name says what they are, as the catalog of schemastore.org has them.
/// The server knows none by itself; it downloads one when such a file is open.
const SCHEMAS: &[(&[&str], &str)] = &[
    (&["package.json"], "https://www.schemastore.org/package.json"),
    (&["tsconfig*.json"], "https://www.schemastore.org/tsconfig.json"),
    (&["jsconfig.json"], "https://www.schemastore.org/jsconfig.json"),
    (&["composer.json"], "https://getcomposer.org/schema.json"),
    (&[".eslintrc", ".eslintrc.json"], "https://www.schemastore.org/eslintrc.json"),
    (&[".prettierrc", ".prettierrc.json"], "https://www.schemastore.org/prettierrc.json"),
    (&[".stylelintrc", ".stylelintrc.json"], "https://www.schemastore.org/stylelintrc.json"),
    (&[".babelrc", ".babelrc.json", "babel.config.json"], "https://www.schemastore.org/babelrc.json"),
    (&[".swcrc"], "https://swc.rs/schema.json"),
    (&["biome.json", "biome.jsonc"], "https://biomejs.dev/schemas/latest/schema.json"),
    (&["deno.json", "deno.jsonc"], "https://raw.githubusercontent.com/denoland/deno/main/cli/schemas/config-file.v1.json"),
    (&["turbo.json"], "https://turborepo.org/schema.json"),
    (&["lerna.json"], "https://www.schemastore.org/lerna.json"),
    (
        &["angular.json"],
        "https://raw.githubusercontent.com/angular/angular-cli/master/packages/angular/cli/lib/config/workspace-schema.json",
    ),
    (&["nest-cli.json"], "https://www.schemastore.org/nest-cli.json"),
    (&["jest.config.json"], "https://www.schemastore.org/jest.json"),
    (&[".mocharc.json", ".mocharc.jsonc"], "https://www.schemastore.org/mocharc.json"),
    (&["nodemon.json"], "https://www.schemastore.org/nodemon.json"),
    (&["typedoc.json"], "https://typedoc.org/schema.json"),
    (&[".lintstagedrc", ".lintstagedrc.json"], "https://www.schemastore.org/lintstagedrc.schema.json"),
    (&[".commitlintrc", ".commitlintrc.json"], "https://www.schemastore.org/commitlintrc.json"),
    (
        &[".markdownlint.json", ".markdownlint.jsonc"],
        "https://raw.githubusercontent.com/DavidAnson/markdownlint/main/schema/markdownlint-config-schema.json",
    ),
    (&["renovate.json", ".renovaterc", ".renovaterc.json"], "https://docs.renovatebot.com/renovate-schema.json"),
    (&["release-please-config.json"], "https://raw.githubusercontent.com/googleapis/release-please/main/schemas/config.json"),
    (&["vercel.json"], "https://openapi.vercel.sh/vercel.json"),
    (&["wrangler.json", "wrangler.jsonc"], "https://www.unpkg.com/wrangler/config-schema.json"),
    (&["firebase.json"], "https://raw.githubusercontent.com/firebase/firebase-tools/master/schema/firebase-config.json"),
    (
        &["devcontainer.json", ".devcontainer.json"],
        "https://raw.githubusercontent.com/devcontainers/spec/main/schemas/devContainer.base.schema.json",
    ),
    (
        &["pyrightconfig.json"],
        "https://raw.githubusercontent.com/microsoft/pyright/main/packages/vscode-pyright/schemas/pyrightconfig.schema.json",
    ),
    (&["global.json"], "https://www.schemastore.org/global.json"),
    (&["appsettings.json", "appsettings.*.json"], "https://www.schemastore.org/appsettings.json"),
    (&["openapi.json", "*.openapi.json"], "https://www.schemastore.org/openapi-3.X.json"),
    (&["*.webmanifest"], "https://www.schemastore.org/web-manifest-combined.json"),
];

struct Web;

export!(Web);

fn server(id: &str, name: &str, file_patterns: &[&str]) -> Server {
    Server {
        id: id.into(),
        name: name.into(),
        // One package has them all, so there is one offer for them all.
        installed_as: Some(PACKAGE.into()),
        languages: "HTML, CSS and JSON".into(),
        file_patterns: file_patterns.iter().map(|pattern| pattern.to_string()).collect(),
        documentation_layout: DocumentationLayout::SignatureFirst,
        saved_text_sources: Vec::new(),
        check_progress: None,
        formats_on_typing: false,
        switches_source_and_header: false,
        action_kinds: Vec::new(),
    }
}

impl Guest for Web {
    fn servers() -> Vec<Server> {
        let json = [
            "*.json",
            "*.jsonc",
            "*.webmanifest",
            ".babelrc",
            ".commitlintrc",
            ".eslintrc",
            ".lintstagedrc",
            ".prettierrc",
            ".renovaterc",
            ".stylelintrc",
            ".swcrc",
        ];
        vec![
            server(HTML, "HTML", &["*.html", "*.htm", "*.xhtml"]),
            server(CSS, "CSS", &["*.css", "*.scss", "*.less"]),
            server(JSON, "JSON", &json),
        ]
    }

    fn locate(server: String) -> ServerSource {
        if ![HTML, CSS, JSON].contains(&server.as_str()) {
            return ServerSource::Unavailable(format!("unknown server {server}"));
        }
        match host::which(&format!("vscode-{server}-language-server")) {
            Some(program) => ServerSource::Installed(Command { program, args: vec!["--stdio".into()], env: Vec::new() }),
            None => ServerSource::Npm(PACKAGE.into()),
        }
    }

    fn initialization_options(server: String) -> Option<String> {
        // Visual Studio Code asks for formatting only when the user wants it, so they offer it only when told to.
        let mut options = json!({ "provideFormatter": true });
        if server == HTML {
            options["embeddedLanguages"] = json!({ "css": true, "javascript": true });
        }
        Some(options.to_string())
    }

    fn configuration(server: String) -> Option<String> {
        let validate = json!({ "validate": true });
        let settings = match server.as_str() {
            // What Reformat Code does comes closest to IntelliJ's HTML code style: lines of 120, at most 2 blank lines kept
            // and none added before `<head>` and `<body>`.
            HTML => json!({
                "html": {
                    "format": {
                        "wrapLineLength": 120,
                        "maxPreserveNewLines": 3,
                        "extraLiners": "",
                        "contentUnformatted": "pre,code,textarea",
                    },
                },
                "css": validate,
                "javascript": {},
            }),
            CSS => json!({ "css": validate, "scss": validate, "less": validate }),
            _ => {
                let schemas: Vec<Value> = SCHEMAS.iter().map(|(files, url)| json!({ "fileMatch": files, "url": url })).collect();
                json!({ "json": { "validate": { "enable": true }, "format": { "enable": true }, "schemas": schemas } })
            }
        };
        Some(settings.to_string())
    }
}
