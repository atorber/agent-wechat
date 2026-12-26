import assert from "node:assert/strict";
import test from "node:test";
import { act } from "react";
import {
  changeNode,
  classNames,
  clickNode,
  collectText,
  findByClass,
  findButtonByText,
  findOneByClass,
  mountWith,
  reactProps,
} from "./fixtures/workplace-react.mjs";
import { makeClient, makeFile, makeLink, makeReport, makeSummary, makeTodo, todayStartMs, todayViewProps } from "./fixtures/workplace-today-fixtures.mjs";

const { APP_REGISTRY } = await import("../src/apps/registry.ts");
const { categoryLabel, formatFileTime } = await import("../src/apps/files/files-format.ts");
const { WorkplaceTodayView, localDateString, todaySummaryQuery } = await import("../src/workplace/workplace-today-view.tsx");

test("localDateString and todaySummaryQuery keep local calendar dates across year and month boundaries", () => {
  assert.equal(localDateString(new Date(2026, 11, 5, 23, 59)), "2026-12-05");
  assert.equal(localDateString(new Date(2027, 0, 1, 0, 1)), "2027-01-01");

  const newYear = new Date(2026, 0, 1, 12);
  const query = todaySummaryQuery(newYear);
  assert.equal(query.get("today"), "2026-01-01");
  assert.equal(query.get("yesterday"), "2025-12-31");
  assert.equal(query.get("tzOffsetMinutes"), String(newYear.getTimezoneOffset()));

  const marchFirst = new Date(2026, 2, 1, 12);
  assert.equal(todaySummaryQuery(marchFirst).get("yesterday"), "2026-02-28");
});

test("Today shows a loading state without Quick Ask, then renders the loaded summary", async () => {
  let resolveSummary;
  const pending = new Promise((resolve) => {
    resolveSummary = resolve;
  });
  const client = makeClient((method, path) => {
    assert.equal(method, "GET");
    assert.match(path, /^\/v1\/apps\/assistant\/today-summary\?/);
    return pending;
  });
  const props = todayViewProps({ client });

  await mountWith([WorkplaceTodayView, props], async ({ container }) => {
    assert.equal(findByClass(container, "today-loading").length, 1);
    assert.match(collectText(container), /Loading Today…/);
    assert.equal(collectText(container).includes("Ask Workplace Copilot"), false);
    assert.equal(findByClass(container, "today-quick-ask").length, 0);

    await act(async () => {
      resolveSummary(makeSummary({ workCircleCount: 3, overdueCount: 1 }));
    });

    assert.equal(findByClass(container, "today-loading").length, 0);
    assert.equal(findByClass(container, "today-quick-ask").length, 1);
    assert.match(collectText(container), /Today’s actions/);
    assert.match(collectText(container), /1 overdue/);
    assert.match(collectText(container), /3 in your work circle/);
  });

  const summaryPath = client.calls[0].path;
  const params = new URLSearchParams(summaryPath.split("?")[1]);
  assert.equal(params.get("serverId"), props.serverId);
  assert.equal(params.get("accountId"), props.accountId);
  assert.ok(params.get("today"));
  assert.ok(params.get("yesterday"));
  assert.ok(params.get("tzOffsetMinutes"));
});

test("Today shows a retryable load error and recovers on Retry", async () => {
  let requests = 0;
  const client = makeClient(() => {
    requests += 1;
    if (requests === 1) return Promise.reject(new Error("summary offline"));
    return makeSummary({ workCircleCount: 2 });
  });

  await mountWith([WorkplaceTodayView, todayViewProps({ client })], async ({ container, settle }) => {
    await settle();
    const alerts = findByClass(container, "today-error");
    assert.equal(alerts.length, 1);
    assert.equal(alerts[0].getAttribute("role"), "alert");
    const text = collectText(alerts[0]);
    assert.match(text, /Couldn’t load Today/);
    assert.match(text, /summary offline/);
    assert.equal(findByClass(container, "today-quick-ask").length, 1);

    await act(async () => {
      clickNode(findButtonByText(alerts[0], "Retry"));
    });
    await settle();
    assert.equal(requests, 2);
    assert.equal(findByClass(container, "today-error").length, 0);
    assert.match(collectText(container), /2 in your work circle/);
  });
});

test("Today shows section empty states for an empty summary", async () => {
  const client = makeClient(() => makeSummary({ overdueCount: 0, workCircleCount: 0 }));
  await mountWith([WorkplaceTodayView, todayViewProps({ client })], async ({ container, settle }) => {
    await settle();
    const text = collectText(container);
    assert.match(text, /You’re caught up/);
    assert.match(text, /Today’s report isn’t ready/);
    assert.match(text, /No recent files/);
    assert.match(text, /No unread links/);
    assert.equal(findByClass(container, "today-todo-row").length, 0);
    assert.equal(findByClass(container, "today-followup-row").length, 0);
    assert.equal(findByClass(container, "today-catchup").length, 0);
    assert.equal(findByClass(container, "today-link-row").length, 0);
  });
});

test("Today actions render overdue state, source links, sender, priority, and follow-up navigation", async () => {
  const start = todayStartMs();
  const openedChats = [];
  const jumped = [];
  const summary = makeSummary({
    overdueCount: 2,
    workCircleCount: 4,
    dueTodos: [
      makeTodo({
        id: "todo-overdue",
        text: "Overdue proposal",
        threadId: "chat-a",
        sourceMessageId: "msg-1",
        dueAt: start - 1,
        priority: "high",
        sourceSenderName: "Alice",
      }),
      makeTodo({ id: "todo-today", text: "Today notes", threadId: "chat-b", dueAt: start + 60_000, priority: "low", sourceMessageId: undefined }),
      makeTodo({ id: "todo-workplace", text: "Workplace reminder", threadId: "__workplace__", dueAt: undefined, priority: "normal" }),
    ],
    dueFollowups: [
      {
        serverId: "s1",
        accountId: "a1",
        threadId: "chat-customer",
        kind: "direct",
        displayName: "  bob",
        company: "Acme",
        stage: "Proposal",
        pinnedNote: "Call Thursday",
        nextFollowupAt: start - 10_000,
      },
      {
        serverId: "s1",
        accountId: "a1",
        threadId: "chat-unnamed",
        kind: "group",
        displayName: "",
        company: "",
        stage: "",
        pinnedNote: "",
        nextFollowupAt: start + 60_000,
      },
    ],
  });
  const client = makeClient(() => summary);
  const props = todayViewProps({
    client,
    onOpenChat: (threadId) => openedChats.push(threadId),
    onJumpToMessage: (threadId, messageId) => jumped.push([threadId, messageId]),
  });

  await mountWith([WorkplaceTodayView, props], async ({ container, settle }) => {
    await settle();

    const metrics = findByClass(container, "today-metric");
    assert.equal(metrics.length, 2);
    assert.equal(classNames(metrics[0]).includes("danger"), true);
    assert.equal(collectText(metrics[0]), "2 overdue");
    assert.equal(collectText(metrics[1]), "4 in your work circle");

    const rows = findByClass(container, "today-todo-row");
    assert.equal(rows.length, 3);
    assert.equal(classNames(rows[0]).includes("overdue"), true);
    const overdueBadges = findByClass(container, "today-due-badge").filter((node) => classNames(node).includes("overdue"));
    assert.equal(overdueBadges.length, 2); // one overdue todo and one overdue follow-up
    assert.match(collectText(rows[0]), /Overdue/);
    assert.match(collectText(rows[1]), /Today/);
    assert.match(collectText(rows[0]), /From Alice/);
    assert.match(collectText(rows[0]), /High/);
    assert.match(collectText(rows[1]), /Low/);
    assert.match(collectText(rows[2]), /Normal/);

    // Workplace todos show a static tag rather than a chat jump control.
    assert.equal(findByClass(rows[2], "workplace-origin-tag").length, 1);
    assert.equal(collectText(findByClass(rows[2], "workplace-origin-tag")[0]), "Workplace");
    assert.equal(findByClass(rows[2], "workplace-origin-link").length, 0);

    const links = findByClass(container, "workplace-origin-link");
    assert.equal(links.length, 2);
    assert.equal(collectText(links[0]), "Chat chat-a");
    assert.equal(collectText(links[1]), "Chat chat-b");

    await act(async () => {
      clickNode(links[0]);
      clickNode(links[1]);
    });
    assert.deepEqual(jumped, [["chat-a", "msg-1"]]);
    assert.deepEqual(openedChats, ["chat-b"]);

    const followups = findByClass(container, "today-followup-row");
    assert.equal(followups.length, 2);
    assert.match(collectText(followups[0]), /bob/);
    assert.match(collectText(followups[0]), /Acme/);
    assert.match(collectText(followups[0]), /Proposal/);
    assert.match(collectText(followups[0]), /Call Thursday/);
    assert.match(collectText(followups[0]), /Overdue/);
    assert.match(collectText(followups[1]), /Unnamed customer/);
    assert.match(collectText(followups[1]), /Today/);
    assert.equal(collectText(findByClass(followups[0], "today-followup-avatar")[0]), "B");
    assert.equal(collectText(findByClass(followups[1], "today-followup-avatar")[0]), "?");

    await act(async () => {
      clickNode(followups[0]);
      clickNode(followups[1]);
    });
    assert.deepEqual(openedChats, ["chat-b", "chat-customer", "chat-unnamed"]);

    // Disabled completion is a separate control from jumping to the source.
    assert.equal(findByClass(container, "today-inline-error").length, 0);
  });
});

test("Today section links open their Workplace apps and enabled app tiles route by id", async () => {
  const opened = [];
  const client = makeClient(() => makeSummary({ workCircleCount: 1 }));
  const props = todayViewProps({ client, onOpenWorkplaceApp: (appId) => opened.push(appId) });

  await mountWith([WorkplaceTodayView, props], async ({ container, settle }) => {
    await settle();
    const expected = [
      ["All todos", "todo"],
      ["Open Daily Report", "report"],
      ["All files", "files"],
      ["All links", "links"],
    ];
    for (const [label] of expected) {
      const link = findButtonByText(container, label);
      assert.equal(classNames(link).includes("today-section-link"), true);
      await act(async () => {
        clickNode(link);
      });
    }
    assert.deepEqual(
      opened,
      expected.map(([, appId]) => appId),
    );

    const tiles = findByClass(container, "today-app-tile");
    const enabledApps = APP_REGISTRY.filter((app) => app.workplaceEnabled && app.WorkplaceView);
    assert.equal(tiles.length, enabledApps.length);
    assert.deepEqual(
      tiles.map((tile) => collectText(findByClass(tile, "today-app-label")[0])),
      enabledApps.map((app) => app.label()),
    );
    assert.equal(
      tiles.every((tile) => reactProps(tile).disabled === false),
      true,
    );
    for (const tile of tiles) {
      await act(async () => {
        clickNode(tile);
      });
    }
    assert.deepEqual(
      opened.slice(4),
      enabledApps.map((app) => app.id),
    );
  });
});

test("Today section links are omitted without an app opener and app tiles become disabled", async () => {
  const client = makeClient(() => makeSummary());
  const props = todayViewProps({ client, onOpenWorkplaceApp: undefined });
  await mountWith([WorkplaceTodayView, props], async ({ container, settle }) => {
    await settle();
    assert.equal(findByClass(container, "today-section-link").length, 0);
    assert.equal(findByClass(container, "today-quick-ask").length, 1);
    const tiles = findByClass(container, "today-app-tile");
    assert.ok(tiles.length > 0);
    assert.equal(
      tiles.every((tile) => reactProps(tile).disabled === true),
      true,
    );
  });
});

test("file category labels and relative date formatting handle every category and invalid timestamps", () => {
  const expected = {
    pdf: "PDF",
    document: "Documents",
    spreadsheet: "Spreadsheets",
    presentation: "Presentations",
    archive: "Archives",
    other: "Other",
  };
  for (const [category, label] of Object.entries(expected)) {
    assert.equal(categoryLabel(category), label);
  }
  assert.equal(categoryLabel("unknown"), "Other");

  const at = new Date(2026, 11, 26, 12, 30).getTime();
  assert.equal(formatFileTime(at), new Date(at).toLocaleDateString());
  assert.equal(formatFileTime(Number.NaN), "");
  assert.equal(formatFileTime(Number.POSITIVE_INFINITY), "");
});

test("Today renders at most five recent files and five unread links with their metadata", async () => {
  const files = Array.from({ length: 6 }, (_, index) =>
    makeFile({ id: `file-${index}`, fileName: `File ${index}.pdf`, category: index === 0 ? "document" : "pdf", messageAt: Date.now() }),
  );
  const links = Array.from({ length: 6 }, (_, index) =>
    makeLink({ id: `link-${index}`, title: `Useful link ${index}`, url: `https://example.com/item-${index}`, aiSummary: `Summary ${index}` }),
  );
  const client = makeClient(() => makeSummary({ recentFiles: files, unreadLinks: links }));

  await mountWith([WorkplaceTodayView, todayViewProps({ client })], async ({ container, settle }) => {
    await settle();
    const fileRows = findByClass(container, "today-file-row");
    assert.equal(fileRows.length, 5);
    assert.match(collectText(fileRows[0]), /File 0\.pdf/);
    assert.match(collectText(fileRows[0]), /Documents/);
    assert.doesNotMatch(collectText(container), /File 5\.pdf/);
    assert.match(collectText(fileRows[0]), /Chat chat-alpha/);

    const linkRows = findByClass(container, "today-link-row");
    assert.equal(linkRows.length, 5);
    assert.match(collectText(linkRows[0]), /Useful link 0/);
    assert.doesNotMatch(collectText(container), /Useful link 5/);
  });
});

test("completing an overdue todo sends one PATCH, disables its checkbox while pending, and decrements only the overdue count", async () => {
  const staleTodo = makeTodo({
    id: "todo overdue/1",
    serverId: "",
    accountId: "",
    threadId: "chat-x",
    text: "Overdue thing",
    dueAt: todayStartMs() - 60_000,
  });
  const upcomingTodo = makeTodo({ id: "todo-upcoming", text: "Upcoming thing", dueAt: todayStartMs() + 60_000 });
  let resolvePatch;
  const patchGate = new Promise((resolve) => {
    resolvePatch = resolve;
  });
  const client = makeClient((method, path) => {
    if (method === "GET") return makeSummary({ dueTodos: [staleTodo, upcomingTodo], overdueCount: 1, workCircleCount: 2 });
    if (method === "PATCH") return patchGate.then(() => ({}));
    throw new Error(`unexpected request: ${method} ${path}`);
  });
  const props = todayViewProps({ client });

  await mountWith([WorkplaceTodayView, props], async ({ container, settle }) => {
    await settle();
    assert.equal(findByClass(container, "today-todo-row").length, 2);
    const badges = findByClass(container, "today-due-badge");
    assert.equal(classNames(badges[0]).includes("overdue"), true);
    assert.equal(classNames(badges[1]).includes("overdue"), false);

    const checkboxes = findByClass(container, "today-checkbox-input");
    assert.equal(checkboxes.length, 2);
    assert.equal(reactProps(checkboxes[0]).disabled, false);

    // Fire twice before the request settles: the in-flight guard allows one PATCH.
    await act(async () => {
      changeNode(checkboxes[0], true);
      changeNode(checkboxes[0], true);
    });

    const patches = client.calls.filter((call) => call.method === "PATCH");
    assert.equal(patches.length, 1);
    const encodedId = encodeURIComponent("todo overdue/1");
    assert.equal(patches[0].path, `/v1/apps/todo/items/${encodedId}`);
    assert.deepEqual(patches[0].body, {
      serverId: props.serverId,
      accountId: props.accountId,
      threadId: "chat-x",
      completed: true,
    });
    assert.equal(classNames(findByClass(container, "today-todo-row")[0]).includes("pending"), true);
    assert.equal(reactProps(findByClass(container, "today-checkbox-input")[0]).disabled, true);

    await act(async () => {
      resolvePatch();
    });
    await settle();

    assert.equal(findByClass(container, "today-todo-row").length, 1);
    assert.match(collectText(container), /Upcoming thing/);
    assert.doesNotMatch(collectText(container), /Overdue thing/);
    assert.match(collectText(findByClass(container, "today-metric")[0]), /0 overdue/);

    // Completing a non-overdue todo leaves the overdue count unchanged.
    const remaining = findByClass(container, "today-checkbox-input")[0];
    await act(async () => {
      changeNode(remaining, true);
    });
    await settle();
    assert.equal(findByClass(container, "today-todo-row").length, 0);
    assert.match(collectText(findByClass(container, "today-metric")[0]), /0 overdue/);
    const patchCalls = client.calls.filter((call) => call.method === "PATCH");
    assert.equal(patchCalls.length, 2);
    assert.equal(patchCalls[1].body.serverId, upcomingTodo.serverId);
    assert.equal(patchCalls[1].body.accountId, upcomingTodo.accountId);
  });
});

test("a failed todo completion keeps the row and shows the server error inline", async () => {
  const todo = makeTodo({ id: "todo-fail", dueAt: todayStartMs() - 10_000 });
  let failPatch = true;
  const client = makeClient((method) => {
    if (method === "GET") return makeSummary({ dueTodos: [todo], overdueCount: 1 });
    if (method === "PATCH") return failPatch ? Promise.reject(new Error("todo locked")) : {};
    throw new Error(`unexpected request: ${method}`);
  });

  await mountWith([WorkplaceTodayView, todayViewProps({ client })], async ({ container, settle }) => {
    await settle();
    await act(async () => {
      changeNode(findByClass(container, "today-checkbox-input")[0], true);
    });
    await settle();

    assert.equal(findByClass(container, "today-todo-row").length, 1);
    assert.equal(classNames(findByClass(container, "today-todo-row")[0]).includes("pending"), false);
    assert.equal(reactProps(findByClass(container, "today-checkbox-input")[0]).disabled, false);
    const alert = findOneByClass(container, "today-inline-error");
    assert.equal(alert.getAttribute("role"), "alert");
    assert.equal(collectText(alert), "Couldn’t complete this todo: todo locked");
    assert.match(collectText(findByClass(container, "today-metric")[0]), /1 overdue/);

    failPatch = false;
    await act(async () => {
      changeNode(findByClass(container, "today-checkbox-input")[0], true);
    });
    await settle();
    assert.equal(findByClass(container, "today-todo-row").length, 0);
    assert.equal(findByClass(container, "today-inline-error").length, 0);
    assert.match(collectText(findByClass(container, "today-metric")[0]), /0 overdue/);
  });
});

test("Refresh reloads the summary and the Refresh button is disabled while the request is pending", async () => {
  let requests = 0;
  let releaseRefresh;
  const gate = new Promise((resolve) => {
    releaseRefresh = resolve;
  });
  const client = makeClient(() => {
    requests += 1;
    return requests === 1 ? makeSummary({ workCircleCount: 1 }) : gate.then(() => makeSummary({ workCircleCount: 9 }));
  });

  await mountWith([WorkplaceTodayView, todayViewProps({ client })], async ({ container, settle }) => {
    await settle();
    assert.match(collectText(container), /1 in your work circle/);
    const refresh = findOneByClass(container, "today-refresh");
    assert.equal(reactProps(refresh).disabled, false);

    await act(async () => {
      clickNode(refresh);
    });
    assert.equal(requests, 2);
    assert.equal(reactProps(findOneByClass(container, "today-refresh")).disabled, true);
    assert.equal(findByClass(container, "today-refreshing").length, 1);

    await act(async () => {
      releaseRefresh();
    });
    await settle();
    assert.equal(reactProps(findOneByClass(container, "today-refresh")).disabled, false);
    assert.equal(findByClass(container, "today-refreshing").length, 0);
    assert.match(collectText(container), /9 in your work circle/);
  });
});

test("Today renders link anchors, safe URL fallback, AI summary priority, description fallback, stars, and unread badges", async () => {
  const links = [
    makeLink({
      id: "link-valid",
      title: "  Design doc  ",
      url: "https://example.com/design?q=1",
      domain: "example.com",
      aiSummary: "  AI synopsis  ",
      description: "Raw description",
      isStarred: true,
    }),
    makeLink({
      id: "link-description",
      title: "",
      url: "http://example.com/raw",
      domain: "example.com",
      aiSummary: "   ",
      description: " Description only ",
      isStarred: false,
    }),
    makeLink({
      id: "link-invalid",
      title: "",
      url: "javascript:alert(1)",
      domain: "",
      aiSummary: "",
      description: "",
      isStarred: false,
    }),
    makeLink({
      id: "link-unsafe",
      title: "",
      url: "https://user:secret@example.com/private",
      domain: "",
      aiSummary: "",
      description: "",
      isStarred: false,
    }),
  ];
  const client = makeClient(() => makeSummary({ unreadLinks: links }));

  await mountWith([WorkplaceTodayView, todayViewProps({ client })], async ({ container, settle }) => {
    await settle();
    const rows = findByClass(container, "today-link-row");
    assert.equal(rows.length, 4);

    const anchors = rows.map((row) => findByClass(row, "today-link-title")[0]);
    assert.equal(anchors[0].tagName, "A");
    assert.equal(anchors[0].getAttribute("href"), "https://example.com/design?q=1");
    assert.equal(anchors[0].getAttribute("target"), "_blank");
    assert.equal(anchors[0].getAttribute("rel"), "noreferrer");
    assert.equal(collectText(anchors[0]), "Design doc");

    assert.equal(anchors[1].tagName, "A");
    assert.equal(anchors[1].getAttribute("href"), "http://example.com/raw");
    assert.equal(collectText(anchors[1]), "example.com");

    // Unsafe or credentialed URLs keep their title text but lose the anchor.
    assert.equal(anchors[2].tagName, "SPAN");
    assert.equal(collectText(anchors[2]), "javascript:alert(1)");
    assert.equal(anchors[3].tagName, "SPAN");
    assert.equal(collectText(anchors[3]), "https://user:secret@example.com/private");

    const summaries = findByClass(container, "today-link-summary");
    assert.equal(summaries.length, 2);
    assert.equal(collectText(summaries[0]), "AI synopsis");
    assert.equal(collectText(summaries[1]), "Description only");

    const stars = findByClass(container, "today-link-star");
    assert.equal(stars.length, 1);
    assert.equal(stars[0].getAttribute("role"), "img");
    assert.equal(stars[0].getAttribute("aria-label"), "Starred link");
    assert.equal(collectText(findByClass(rows[0], "today-link-unread")[0]), "Unread");
    assert.equal(findByClass(rows[0], "today-link-domain").length, 1);
    assert.equal(findByClass(rows[2], "today-link-domain").length, 0);
    assert.match(collectText(rows[0]), /Chat chat-alpha/);
  });
});

test("Today shows the yesterday catch-up only when today is missing and yesterday exists, and report controls open Daily Report", async () => {
  const opened = [];
  const todayReport = makeReport({ day: "2026-12-26", content: "## Heading\n\nToday shipped the cockpit." });
  const yesterdayReport = makeReport({ day: "2026-12-25", content: "- Yesterday closed the milestone." });
  const cases = [
    { name: "neither", summary: makeSummary(), reportRow: false, catchup: false },
    { name: "today only", summary: makeSummary({ todayReport }), reportRow: true, catchup: false },
    { name: "yesterday only", summary: makeSummary({ yesterdayReport }), reportRow: false, catchup: true },
    { name: "both", summary: makeSummary({ todayReport, yesterdayReport }), reportRow: true, catchup: false },
  ];

  for (const testCase of cases) {
    const client = makeClient(() => testCase.summary);
    const props = todayViewProps({ client, onOpenWorkplaceApp: (appId) => opened.push(appId) });
    await mountWith([WorkplaceTodayView, props], async ({ container, settle }) => {
      await settle();
      const reportRows = findByClass(container, "today-report-row");
      const catchups = findByClass(container, "today-catchup");
      assert.equal(reportRows.length, testCase.reportRow ? 1 : 0, testCase.name);
      assert.equal(catchups.length, testCase.catchup ? 1 : 0, testCase.name);

      if (testCase.reportRow) {
        assert.match(collectText(reportRows[0]), /Today shipped the cockpit/);
        await act(async () => {
          clickNode(reportRows[0]);
        });
        assert.equal(opened.at(-1), "report", testCase.name);
      }
      if (testCase.catchup) {
        assert.match(collectText(catchups[0]), /Yesterday closed the milestone/);
        assert.match(collectText(catchups[0]), /Yesterday’s catch-up/);
        assert.match(collectText(catchups[0]), /2026-12-25/);
        await act(async () => {
          clickNode(findByClass(catchups[0], "today-catchup-btn")[0]);
        });
        assert.equal(opened.at(-1), "report", testCase.name);
      }
    });
  }
  assert.equal(opened.length, 3);
});

test("Today report with no preview text falls back to the no-preview copy", async () => {
  const client = makeClient(() => makeSummary({ todayReport: makeReport({ content: "# Heading only\n---" }), yesterdayReport: makeReport({ content: "" }) }));
  await mountWith([WorkplaceTodayView, todayViewProps({ client })], async ({ container, settle }) => {
    await settle();
    assert.match(collectText(findByClass(container, "today-report-row")[0]), /No text preview available/);
    // Today exists, so yesterday never appears as catch-up here.
    assert.equal(findByClass(container, "today-catchup").length, 0);
  });
});
