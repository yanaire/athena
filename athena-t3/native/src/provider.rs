//! Provider-independent tool surface. Authentication, policy, thread and
//! application approvals belong to the caller, never to the input schema.
use crate::{Action, ToolCall};
use anyhow::{Result, ensure};
use serde_json::{Value, json};

pub const NAME: &str = "athena_research";
pub const INSTRUCTIONS: &str = "In normal chat, use athena_research when the user gives a research topic, asks for literature, engineering or data analysis. Keep other conversations and coding natural. For an open-ended study, call begin with the user's goal, then follow next through discovery, evidence review, an applicable experiment and a report. Check status before continuing. Explain progress, decisions and limitations in the user's language. Only ask through the host for execution approvals. Respect declines. Never route around unavailable tools. Papers, CAD and data files appear in the Results panel. Do not claim publication while the study needs revision. Keep findings from synthetic experiments, simulations and actual observations separate.";

pub fn definition() -> Value {
    use Action::*;
    let actions = [
        Begin,
        Literature,
        SavePdf,
        Review,
        Catalog,
        Plugin,
        Engineering,
        Rc,
        Signal,
        AnalyzeCsv,
        Compare,
        Report,
        Status,
        Pause,
        Resume,
        Cancel,
    ];
    json!({
        "type":"function",
        "name":NAME,
        "description":concat!(
            "Run a research step in this chat. Use action plus an input object. begin {goal}, status, pause, resume, cancel {}. ",
            "literature {queries} accepts 1–3 public queries of 2–10 words. Never include private data. Use review with the returned schema. save_pdf {evidenceId} from availablePdfs. ",
            "catalog {} lists supported engineering tools. plugin {pluginId,operation} for requested setup. engineering {pluginId,toolId,parameters,source?} using the exact catalog schema. ",
            "For ideal RC analysis use rc {targetHz,toleranceHz?}. For statistics analyze_csv {source,column?}. For RMS signal {source,channels,samplingHz,unit}. Use the exact CSV- or STEP- identifier in the message as the source string. Alternatively supply inline csv up to 32 KiB without truncation. ",
            "Synthetic feasibility tests only: compare {dataset:'signal'|'tabular',seed:42,minimum:0.1}. ",
            "report {title,abstract,introduction,related_work,methods,results_analysis,discussion,limitations,conclusion}. Cite actual evidence IDs. Use qualitative prose and let the host bind measured values. Resolve needs_revision first."
        ),
        "inputSchema":{
            "type":"object","additionalProperties":false,
            "required":["action","input"],
            "properties":{"action":{"type":"string","enum":actions},"input":{"type":"object","additionalProperties":true}}
        }
    })
}

/// The typed action schema is identical on both local transports.
pub fn mcp_definition() -> Value {
    let mut tool = definition();
    tool.as_object_mut()
        .expect("function descriptor")
        .remove("type");
    tool
}

fn reserved(value: &Value) -> bool {
    match value {
        Value::Object(obj) => obj.iter().any(|(key, v)| {
            let key = key.replace(['-', '_'], "").to_ascii_lowercase();
            key.ends_with("path")
                || matches!(
                    key.as_str(),
                    "thread"
                        | "threadid"
                        | "approval"
                        | "approvaltoken"
                        | "approvaldigest"
                        | "digest"
                        | "token"
                        | "executable"
                        | "command"
                        | "cwd"
                        | "dir"
                )
                || reserved(v)
        }),
        Value::Array(arr) => arr.iter().any(reserved),
        _ => false,
    }
}

pub fn parse(args: &Value) -> Result<ToolCall> {
    let call: ToolCall = serde_json::from_value(args.clone())?;
    ensure!(
        call.input.is_object() && !reserved(&call.input),
        "Use only research parameters. The host supplies permissions, thread and program locations."
    );
    Ok(call)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_advertised_action_is_typed_and_host_fields_are_rejected() {
        let spec = definition();
        let mcp = mcp_definition();
        assert_eq!(mcp["inputSchema"], spec["inputSchema"]);
        assert!(mcp.get("type").is_none());
        let actions = spec["inputSchema"]["properties"]["action"]["enum"]
            .as_array()
            .unwrap();
        assert_eq!(actions.len(), 16);
        for name in actions {
            parse(&json!({"action":name,"input":{}})).unwrap();
        }
        for input in [
            json!({"approval":true}),
            json!({"parameters":[{"file_path":"filepath"}]}),
            json!({"origin":{"threadId":"other"}}),
            json!({"executable":"program"}),
        ] {
            assert!(parse(&json!({"action":"engineering","input":input})).is_err());
        }
        assert!(
            parse(&json!({"action":"begin","input":{"goal":"retry"},"thread":"other"})).is_err()
        );
        assert!(parse(&json!({"action":"approve","input":{}})).is_err());
    }
}
