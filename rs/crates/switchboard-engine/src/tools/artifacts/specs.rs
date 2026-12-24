//! What a model is told about the tools for artifacts.

use serde_json::{Value, json};

/// The description, the properties of the input and the ones that are required; `None` for other tools.
pub(crate) fn spec(name: &str) -> Option<(&'static str, Value, Value)> {
    let artifact = json!({"type": "string", "description": "ID or address of the artifact."});
    let keep_files = json!({
        "type": "boolean",
        "description": "Whether the new version starts with the files of the current one; otherwise it has only the new \
                        files.",
    });
    let based_on = json!({
        "type": "integer",
        "description": "The version you worked from; `artifact_get` says which one is there. Needed for an artifact \
                        that has one. When someone uploaded another one meanwhile, yours is refused.",
    });
    Some(match name {
        "artifact_list" => (
            "Lists the artifacts your crew can open, the ones changed last first.",
            json!({
                "search": {"type": "string", "description": "Part of the title."},
            }),
            json!([]),
        ),
        "artifact_get" => (
            "Shows an artifact: its title, version, files, who can open it and how long it is kept.",
            json!({
                "artifact": artifact,
                "skip_files": {
                    "type": "integer",
                    "description": "Leaves out so many files; 200 are shown at once.",
                },
            }),
            json!(["artifact"]),
        ),
        "artifact_create" => (
            "Creates an artifact without files, for a tool of an MCP server that uploads into it: get it an upload link \
             with `artifact_link`. For files of your sandbox use `artifact_upload`, which creates one itself.",
            json!({
                "title": {"type": "string"},
                "keep_hours": {"type": "integer", "description": "For how long it is kept; 24 by default."},
            }),
            json!(["title"]),
        ),
        "artifact_upload" => (
            "Puts a file or a whole directory of your sandbox into an artifact and returns its address. With `title` it \
             becomes a new artifact, with `artifact` and `based_on` a new version of one. At first only your crew can open a new one: \
             share it before you give its address to people. For a web page upload the directory with its \
             `index.html`. At most 30 MB per file and 2000 files.",
            json!({
                "path": {"type": "string", "description": "A file or a directory."},
                "title": {"type": "string", "description": "What people see as the name of a new artifact."},
                "artifact": artifact,
                "based_on": based_on,
                "keep_files": keep_files,
            }),
            json!(["path"]),
        ),
        "artifact_download" => (
            "Writes the files of an artifact into a directory of your sandbox; files that are there are replaced. At \
             most 30 MB per file.",
            json!({
                "artifact": artifact,
                "path": {"type": "string", "description": "The directory; it is created if it is missing."},
                "files": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Only these files or directories of the artifact.",
                },
                "version": {"type": "integer", "description": "An older version; only for artifacts you may edit."},
            }),
            json!(["artifact", "path"]),
        ),
        "artifact_link" => (
            "Returns a link to one artifact for a tool of an MCP server that reads files from a link or uploads into \
             one. It works for an hour, without a sign-in. A tool that exports results announces only its own files, so \
             make its upload link without `keep_files`. Never give a link to people: they get the artifact's address.",
            json!({
                "artifact": artifact,
                "for": {
                    "type": "string",
                    "enum": ["read", "upload"],
                    "description": "What the tool does with it. An upload link takes one new version.",
                },
                "version": {"type": "integer", "description": "For reading: another version than the current one."},
                "based_on": based_on,
                "keep_files": keep_files,
            }),
            json!(["artifact", "for"]),
        ),
        "artifact_recipients" => (
            "Finds people and groups of the organisation by name, with the IDs `artifact_share` takes.",
            json!({
                "search": {"type": "string", "description": "At least two letters of the name."},
            }),
            json!(["search"]),
        ),
        "artifact_share" => (
            "Gives people, groups, everyone in the organisation or other crews of your workspace a right to an artifact, \
             changes it or takes it away. What is shared with people is kept for 90 days. At least one person always \
             may edit it: if you name nobody, that is the person who started your crew.",
            json!({
                "artifact": artifact,
                "with": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "kind": {"type": "string", "enum": ["person", "group", "organisation", "crew"]},
                            "id": {"type": "string", "description": "Not for the organisation."},
                        },
                        "required": ["kind"],
                    },
                },
                "right": {
                    "type": "string",
                    "enum": ["read", "edit", "none"],
                    "description": "Who may edit can also share, replace and delete it. The organisation can only read.",
                },
            }),
            json!(["artifact", "with", "right"]),
        ),
        "artifact_update" => (
            "Renames an artifact or changes how long it is kept.",
            json!({
                "artifact": artifact,
                "title": {"type": "string"},
                "keep_hours": {
                    "type": "integer",
                    "description": "From now on; at most 2160 (90 days). A new version starts the time again.",
                },
            }),
            json!(["artifact"]),
        ),
        "artifact_delete" => (
            "Deletes an artifact with all its versions, for everyone and for good.",
            json!({"artifact": artifact}),
            json!(["artifact"]),
        ),
        _ => return None,
    })
}
