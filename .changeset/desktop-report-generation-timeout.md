---
"@agent-wechat/desktop": patch
---

Wait for a daily report while the bundled apps-service generates it. The desktop proxy gave every apps-service request 30 seconds, so writing a report, which runs a model turn of up to three minutes inside the request, was reported as unreachable even though the report completed moments later. The report generation route now gets its own 200-second budget.
