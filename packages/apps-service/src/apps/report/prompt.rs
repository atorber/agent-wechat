//! The prompt handed to the model for one report.

use super::{
    digest::{build_chat_log, DigestMessage},
    store::ReportKind,
};

const MAX_PREVIOUS_CHARS: usize = 20_000;

/// The report a regeneration starts from.
pub(super) struct PreviousReport {
    pub content: String,
    pub generation: i64,
}

/// Build the prompt for one report: what the day covers, the three-section
/// structure to answer with, the previous report to update when there is one,
/// the Work Circle / Soul context (so the model weights decision-makers and
/// client POCs over our own team), and the chat log itself.
pub(super) fn build_prompt(
    day: &str,
    messages: &[DigestMessage],
    time_zone: Option<&str>,
    previous: Option<&PreviousReport>,
    kind: ReportKind,
    name: &str,
    soul_context: Option<&str>,
) -> String {
    let mut parts = vec![opening(day, kind, name), structure(kind)];
    if let Some(soul_context) = soul_context {
        parts.push(soul_context.to_string());
    }
    if let Some(previous) = previous {
        let content: String = previous.content.chars().take(MAX_PREVIOUS_CHARS).collect();
        parts.push(format!(
            "这是当天已经生成过的上一版日报（第 {} 次生成）：\n<previous_report>\n{content}\n</previous_report>",
            previous.generation
        ));
        parts.push(
            "请基于上一版日报和下面的最新聊天记录更新它：保留仍然准确的内容，合并或改写重复的、已过时的内容，补充新出现的信息。沿用上面的三节结构，最后输出更新后的完整日报正文。"
                .to_string(),
        );
    }
    parts.push(format!(
        "<chat_log day=\"{day}\">\n{}\n</chat_log>",
        build_chat_log(messages, time_zone)
    ));
    parts.join("\n\n")
}

fn opening(day: &str, kind: ReportKind, name: &str) -> String {
    match kind {
        ReportKind::All => format!(
            "你是一名微信聊天日报助手。下面是 {day} 当天所有微信聊天（包括私聊和群聊）的聊天记录。请据此生成当天的中文总日报。"
        ),
        ReportKind::Group => format!(
            "你是一名微信聊天日报助手。下面是 {day} 当天微信群聊「{name}」的聊天记录。请据此生成这个群聊当天的中文日报。"
        ),
        ReportKind::Direct => format!(
            "你是一名微信聊天日报助手。下面是 {day} 当天与「{name}」这个微信私聊会话的聊天记录（只有一对一私聊，不含群聊）。请据此生成这个私聊会话当天的中文日报。"
        ),
    }
}

fn structure(kind: ReportKind) -> String {
    let max_points = if kind == ReportKind::All { 5 } else { 8 };
    let overall = if kind == ReportKind::All {
        "这是所有聊天的总日报，只挑最重要的事。"
    } else {
        ""
    };
    [
        "请严格按下面的 Markdown 结构输出，只写这三节，不要写其它标题、前言或解释，也不要用代码围栏：",
        "",
        "## 一句话总结",
        "（一句话，不超过 60 字，概括当天最值得关注的事）",
        "",
        "## 重点内容",
        "- （每条一句话：结论、约定、时间节点或值得记住的信息，注明相关联系人或群名）",
        "",
        "## 可能待办",
        "- [ ] （从聊天中能看出的后续事项：谁要做什么、什么时候；没有就写「无」）",
        "",
        "要求：",
        &format!("- 简洁：重点内容最多 {max_points} 条，每条一行，不要逐条复述聊天。{overall}"),
        "- 可能待办只写有依据的事项，不要编造；没有就写「无」。",
        "- 只依据给出的聊天记录，忽略寒暄和没有信息量的内容。",
    ]
    .join("\n")
}
