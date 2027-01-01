use super::*;
use crate::pm_command;
use clap::CommandFactory;
pub(super) const READ: &str = "read";

fn object(fields: Value, required: &[&str]) -> Value {
    json!({"type":"object","properties":fields,"required":required,"additionalProperties":false})
}
fn list(item: Value) -> Value {
    json!({"type":"array","items":item,"maxItems":128})
}
fn text() -> Value {
    json!({"type":"string","minLength":1})
}
// One capability boundary for the author schema and dispatch. Adding an
// operator command to the CLI does not grant it to model callers.
const AUTHOR_OPERATIONS: &[&str] = &[
    "intake",
    "evidence",
    "validate",
    "coverage",
    "plan",
    "trace",
    "impact",
    "status",
    "delivery",
    "questions",
    "materials",
    "inspect",
    "fingerprint",
];
fn operations() -> Vec<(String, Vec<clap::Arg>)> {
    let cli = pm_command::Cli::command();
    pm_command::OPERATIONS
        .iter()
        .filter(|op| AUTHOR_OPERATIONS.contains(&op.name))
        .map(|op| {
            (
                op.name.into(),
                cli.find_subcommand(op.name)
                    .map(|cmd| {
                        cmd.get_arguments()
                            .filter(|arg| !(op.name == "evidence" && arg.get_id() == "id"))
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default(),
            )
        })
        .collect()
}
fn pm() -> ToolSpec {
    let mut spec = tools::spec(
        "pm",
        tool_text!(chat.pm),
        json!({"command":{"type":"string","enum":AUTHOR_OPERATIONS},"args":{"type":"object"}}),
        &["command", "args"],
    );
    let variants = operations()
        .into_iter()
        .map(|(name, args)| {
            let mut fields = json!({});
            let mut required = vec![];
            for arg in &args {
                let key = arg.get_id().as_str();
                if arg.is_required_set() {
                    required.push(key)
                }
                fields[key] = match arg.get_action() {
                    _ if key == "mnemonic" => json!({"type":"string","pattern":crate::sources::MNEMONIC_PATTERN,"maxLength":crate::sources::MNEMONIC_MAX,"not":{"pattern":"^EVD-"}}),
                    _ if matches!(key, "start" | "end") => json!({"type":"integer","minimum":1}),
                    clap::ArgAction::SetTrue => json!({"type":"boolean"}),
                    clap::ArgAction::Append => list(text()),
                    _ => text(),
                };
            }
            let mut shape = object(fields, &required);
            if name == "evidence" {
                // Only the operator can select an existing CLI naming convention.
                // Each locator is complete, with no ignored fields from the other form.
                let variants = [["source","locator"].as_slice(), &["repo","path","start","end"]]
                    .map(|basis| {
                        let mut keys = vec!["mnemonic","claim"];
                        keys.extend_from_slice(basis);
                        let mut fields=shape["properties"].clone();
                        fields.as_object_mut().unwrap().retain(|key,_|keys.contains(&key.as_str()));
                        object(fields,&keys)
                    });
                shape=json!({"oneOf":variants});
            } else if name=="inspect" {
                shape["not"]=json!({"required":["baseline","source"],"properties":{"source":{"const":true}}});
            }
            json!({"properties":{"command":{"const":name},"args":shape}})
        })
        .collect::<Vec<_>>();
    spec.parameters["oneOf"] = json!(variants);
    spec
}
pub(in crate::runtime) fn native_args(a: &Value) -> Result<Value> {
    let command = tools::string(a, "command")?;
    let (_, args) = operations()
        .into_iter()
        .find(|(name, _)| name == command)
        .context("Unknown operation")?;
    let mut argv = vec![];
    for arg in args {
        let Some(v) = a["args"].get(arg.get_id().as_str()) else {
            continue;
        };
        if v == false {
            continue;
        }
        for item in v
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(std::slice::from_ref(v))
        {
            if let Some(flag) = arg.get_long() {
                argv.push(format!("--{flag}"))
            }
            if let Some(n) = item.as_u64() {
                argv.push(n.to_string());
            } else if item != true {
                let raw = item.as_str().context("Expected string")?;
                ensure!(!raw.starts_with('-'), "Unexpected option");
                argv.push(raw.to_string());
            }
        }
    }
    if command != "plan" {
        use clap::Parser;
        pm_command::Cli::try_parse_from(
            ["pm", command]
                .into_iter()
                .chain(argv.iter().map(String::as_str)),
        )?;
    }
    Ok(json!({"command":command,"args":argv}))
}
fn search() -> ToolSpec {
    let mut spec = tools::spec(
        "search",
        tool_text!(chat.search),
        json!({"query":{"type":"string"},"scope":{"type":"string"},"filters":{"type":"object"},"limit":{"type":"integer","minimum":1,"maximum":100},"cursor":text()}),
        &["query", "scope"],
    );
    let documents = object(json!({"kind":text(),"context":text()}), &[]);
    let context = object(json!({"repo":text(),"context":text()}), &[]);
    let source = object(json!({"source_id":text()}), &["source_id"]);
    let snapshot = object(
        json!({"source_id":{"type":"string","pattern":"^REPO-[A-Za-z0-9][A-Za-z0-9_-]{0,79}$"},"snapshot_id":text()}),
        &["source_id", "snapshot_id"],
    );
    spec.parameters["oneOf"] = json!([
        {"properties":{"scope":{"enum":["current","history","runs"]},"filters":documents}},
        {"properties":{"scope":{"enum":["repository","openwiki"]},"query":text(),"filters":context}},
        {"properties":{"scope":{"const":"source"},"query":{"const":""},"filters":object(json!({}),&[])}},
        {"required":["filters"],"properties":{"scope":{"const":"source"},"filters":{"oneOf":[source,snapshot]}}}
    ]);
    spec
}

impl State {
    pub(in crate::runtime) fn specs(&self) -> Vec<ToolSpec> {
        let line = json!({"type":"integer","minimum":1});
        let option = object(
            json!({"label":text(),"description":text()}),
            &["label", "description"],
        );
        let question = object(
            json!({"id":text(),"header":text(),"question":text(),"premise":{"enum":["allocation_capacity"]},"options":list(option),"affected":list(text())}),
            &["id", "header", "question"],
        );
        let decision = object(
            json!({"kind":{"enum":["decision","estimate","allocation_capacity"]},"scope":text(),"conclusion":text(),"answer_refs":list(text()),"affected":list(text()),"expected_days":{"type":"number","exclusiveMinimum":0}}),
            &["kind", "scope", "conclusion", "answer_refs", "affected"],
        );
        let remainder = object(
            json!({"question_ref":text(),"scope":text()}),
            &["question_ref", "scope"],
        );
        let step = object(
            json!({"id":text(),"description":text(),"outputs":list(text()),"status":{"enum":["pending","in_progress","completed"]}}),
            &["id", "description", "status"],
        );
        let citation = object(
            json!({"source_ref":text(),"start_line":line,"end_line":line}),
            &["source_ref", "start_line", "end_line"],
        );
        let citation = json!({"anyOf":[citation,object(json!({"evidence_ref":text()}),&["evidence_ref"]),object(json!({"decision_ref":text()}),&["decision_ref"])]});
        let skill = object(
            json!({"kind":{"const":"skill"},"name":text()}),
            &["kind", "name"],
        );
        let locator = object(json!({"path":text(),"sha256":text()}), &["path", "sha256"]);
        let mut read = tools::spec(
            READ,
            tool_text!(chat.read),
            json!({"target":{"anyOf":[text(),locator,skill]},"start_line":line,"end_line":line}),
            &["target"],
        );
        read.parameters["if"] = json!({"properties":{"target":skill}});
        read.parameters["then"] = json!({"properties":{"start_line":false,"end_line":false}});
        vec![
            search(),
            read,
            tools::spec(
                "write_draft",
                tool_text!(chat.write_draft),
                json!({"target":text(),"base_ref":{"type":["null","string"]},"content":text(),"citations":list(citation)}),
                &["target", "base_ref", "content", "citations"],
            ),
            tools::spec(
                "ask_clarification",
                tool_text!(chat.ask_clarification),
                json!({"questions":list(question)}),
                &["questions"],
            ),
            tools::spec(
                "propose_decision",
                tool_text!(chat.propose_decision),
                json!({"title":text(),"decisions":list(decision),"unresolved":list(remainder)}),
                &["title", "decisions", "unresolved"],
            ),
            tools::spec(
                "update_plan",
                tool_text!(chat.update_plan),
                json!({"steps":list(step)}),
                &["steps"],
            ),
            pm(),
        ]
    }
}
