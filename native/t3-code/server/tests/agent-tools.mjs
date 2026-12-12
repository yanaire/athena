import assert from "node:assert/strict";

export async function agentTools(endpoint, prompt) {
  assert.match(endpoint.url, /^http:\/\/127\.0\.0\.1:\d+\/mcp$/);
  let id = 0;
  const post = (method, params = {}, headers = endpoint.http_headers) =>
    fetch(endpoint.url, {
      method: "POST",
      headers: { "content-type": "application/json", ...headers },
      signal: AbortSignal.timeout(10000),
      body: JSON.stringify({ jsonrpc: "2.0", id: ++id, method, params }),
    });
  const rpc = async (method, params) => {
    const response = await post(method, params);
    assert.equal(response.status, 200);
    const data = await response.json();
    assert.equal(data.error, undefined, JSON.stringify(data.error));
    return data.result;
  };
  const call = async (name, args = {}, blocked = false) => {
    const result = await rpc("tools/call", { name, arguments: args });
    assert.equal(Boolean(result.isError), blocked, result.content[0].text.slice(0, 170));
    return result.structuredContent;
  };
  assert.equal((await post("initialize", {}, {})).status, 401);
  assert.equal(
    (await post("initialize", {}, { ...endpoint.http_headers, origin: "https://example.invalid" }))
      .status,
    401,
  );
  assert.equal(
    (await rpc("initialize", { protocolVersion: "2025-06-18" })).protocolVersion,
    "2025-06-18",
  );
  const { tools } = await rpc("tools/list");
  assert.ok(tools.some((t) => t.name === "t3_thread_read"));
  assert.ok(!tools.some((t) => t.name.startsWith("athena") || t.name === "t3_submit_output"));
  const parent = (await call("orchestrator_capabilities")).parentThreadId;
  const { threads } = await call("t3_thread_list");
  assert.ok(threads.some((t) => t.threadId === parent));
  if (prompt === "mcp-device-disabled") {
    assert.ok(!tools.some((t) => t.name.startsWith("device_")));
    return;
  }
  if (prompt === "mcp-device") {
    const { execFileSync } = await import("node:child_process");
    const { existsSync } = await import("node:fs");
    const listed = await call("device_list", { hostId: "local" });
    assert.ok(listed.devices.some((v) => v.id === "SIM-11"));
    assert.deepEqual(listed.open, []);
    await call("device_screenshot", {}, true);
    await call("device_open", { hostId: "local" }, true);
    const opened = await call("device_open", { hostId: "local", deviceId: "SIM-11" });
    assert.equal(opened.device.name, "iPhone 17");
    const tool = opened.agentDevice;
    assert.ok(tool.targetArgs.includes("SIM-11"));
    const result = JSON.parse(
      execFileSync(tool.command, ["snapshot", "-i"], { timeout: 5000, encoding: "utf8" }),
    );
    assert.equal(result.target, "SIM-11");
    assert.equal(result.session, tool.session);
    assert.throws(() =>
      execFileSync(tool.command, ["snapshot", "--session=outside"], {
        stdio: "ignore",
        timeout: 5000,
      }),
    );
    const snap = await rpc("tools/call", { name: "device_screenshot", arguments: {} });
    assert.equal(snap.content[1]?.mimeType, "image/png");
    assert.equal(snap.structuredContent.screenshot.width, 290);
    assert.equal(snap.structuredContent.screenshot.height, 600);
    await call("device_close", {});
    assert.ok(!existsSync(tool.command));
    await call("device_screenshot", {}, true);
    return;
  }
  if (prompt === "mcp-html") {
    const html =
      '<style>h2{font-size:18px}#card{height:154px}</style><h2>테스트</h2><div id="card">Before</div>' +
      '<script>document.querySelector("#card").textContent="ready";console.log("inline-ok");</script>';
    const { content, structuredContent: preview } = await rpc("tools/call", {
      name: "html_preview",
      arguments: { html, width: 410, appearance: "light" },
    });
    assert.ok(preview, content[0].text.slice(0, 200));
    assert.equal(content[1].mimeType, "image/png");
    assert.equal(preview.width, 410);
    assert.ok(
      preview.contentHeight >= 154 && preview.contentHeight < 350,
      `Unexpected inline preview height: ${preview.contentHeight}px for a ${preview.width}px viewport`,
    );
    assert.ok(
      preview.consoleMessages.some((m) => m.text === "inline-ok"),
      JSON.stringify(preview.consoleMessages),
    );
    await call("html_preview", { path: "/tmp/page.html" }, true);
    await call("html_preview", { html: "<img src='/tmp/local.png'>" }, true);
    await call("html_preview", { html: "<section style='height:100vh'></section>" }, true);
    const { htmlRender } = await call("html_render", { html, title: "차트", height: 230 });
    assert.ok(htmlRender.attachmentId);
    assert.equal(htmlRender.heights.length, 9);
    return;
  }
  if (prompt === "mcp-preview-off") {
    assert.ok(!tools.some((t) => t.name.startsWith("preview_")));
    return;
  }
  if (prompt === "mcp-preview-take") {
    const status = await call("preview_open", {
      url: process.env.T3_TEST_PAGE + "/agent",
      open: false,
    });
    assert.equal(status.control.owner, "agent");
    const waiting = call("preview_wait_for", { text: "not available" }, true);
    await fetch(process.env.T3_TEST_PAGE + "/ready");
    await waiting;
    assert.equal((await call("preview_status")).control.owner, "human");
    await call("preview_act", { action: "press", key: "Enter" }, true);
    const snapshot = await call("preview_snapshot");
    assert.ok(snapshot.visibleText.includes("Test page"));
    return;
  }
  if (prompt === "mcp-preview") {
    const { readFileSync } = await import("node:fs");
    const { resolve } = await import("node:path");
    const port = Number(new URL(process.env.T3_TEST_PAGE).port);
    assert.equal((await call("preview_status")).tabId, null);
    const tab = await call("preview_open", {
      target: { kind: "environment-port", port, path: "/agent" },
      open: false,
    });
    assert.equal(tab.title, "Fixture");
    assert.equal(tab.control.ownedByCaller, true);
    assert.equal(tab.tabs.length, 1);
    assert.equal(
      (
        await call("preview_resize", {
          mode: "preset",
          preset: "iphone-12-pro",
          orientation: "landscape",
        })
      ).viewport.width,
      844,
    );
    assert.equal(
      (await call("preview_set_appearance", { colorScheme: "dark" })).colorScheme,
      "dark",
    );
    assert.equal((await call("preview_recording_start")).recording, true);
    const { content, structuredContent: snap } = await rpc("tools/call", {
      name: "preview_snapshot",
      arguments: { includeImage: true, save: true },
    });
    assert.equal(content[1].type, "image");
    assert.equal(Buffer.from(content[1].data, "base64").subarray(1, 4).toString(), "PNG");
    assert.equal(readFileSync(snap.screenshotPath).subarray(1, 4).toString(), "PNG");
    assert.equal(snap.screenshot.width, 844);
    const locator = "aria-ref=" + snap.accessibilityTree.find((n) => n.role === "textbox").ref;
    await call("preview_act", { action: "type", locator, clear: true, text: "안녕 T3" });
    await call("preview_act", { action: "press", key: "!" });
    const evaluate = async (expression) => (await call("preview_evaluate", { expression })).value;
    assert.equal(await evaluate("document.querySelector('input').value"), "안녕 T3!");
    const { selected } = await call("preview_act", {
      action: "select",
      selector: "#options",
      values: ["Second"],
    });
    assert.deepEqual(selected, ["two"]);
    await call(
      "preview_act",
      { action: "upload", selector: "#file", paths: [resolve("readme.md")] },
      true,
    );
    await call("preview_wait_for", {
      selector: "button",
      text: "Test page",
      urlIncludes: "/agent",
    });
    await call("preview_snapshot");
    await call("preview_act", { action: "hover", locator }, true);
    await call("preview_act", { action: "click", selector: "button" });
    await call("preview_wait_for", { urlIncludes: "/selected", timeoutMs: 5000 });
    const result = await call("preview_recording_stop");
    assert.equal(result.mimeType, "video/mp4");
    assert.equal(readFileSync(result.path).subarray(4, 8).toString(), "ftyp");
    assert.ok(result.sizeBytes > 100);
    await call("preview_navigate", { url: "file:///tmp/forbidden" }, true);
    await call("preview_navigate", { url: process.env.T3_TEST_PAGE + "/agent" });
    assert.equal(
      (await call("preview_open", { reuseExistingTab: false, open: false })).tabs.length,
      2,
    );
    return;
  }
  if (prompt === "mcp-handoff") {
    const { links } = await call("t3_environment_links");
    const result = await call("t3_thread_handoff", {
      environmentId: links[0].environmentId,
      continuationPrompt: "Finish after moving.",
    });
    assert.equal(result.state, "proposed");
    return;
  }
  if (prompt === "mcp-remote-restart") {
    const {
      links: [{ environmentId }],
    } = await call("t3_environment_links");
    const { projects } = await call("t3_project_list", { environmentId });
    const job = await call("delegate_task", {
      target: { environmentId, projectId: projects[0].id },
      task: "pause child",
      title: "Delayed task",
      mode: "async",
    });
    assert.ok(job.next);
    return;
  }
  if (prompt === "mcp-forward") {
    const { links } = await call("t3_environment_links");
    assert.equal(links.length, 1);
    const { environmentId } = links[0];
    const { projects } = await call("t3_project_list", { environmentId });
    const args = {
      environmentId,
      title: "Forwarded 👋",
      projectId: projects[0].id,
      clientRequestId: "forwarded",
    };
    await call("t3_thread_launch", { ...args, runtimeMode: "full-access" }, true);
    const thread = await call("t3_thread_launch", args);
    const { threadId } = thread;
    assert.ok(threadId);
    assert.equal((await call("t3_thread_launch", args)).threadId, threadId);
    const target = { environmentId, threadId };
    const read = await call("t3_thread_read", target);
    assert.equal(read.thread.runtimeMode, "approval-required");
    const posted = await call("t3_thread_send", { ...target, message: "Hello from another host" });
    const waited = await call("t3_thread_wait", {
      ...target,
      runId: posted.runId,
      timeoutMs: 6000,
    });
    assert.equal(waited.status, "completed");
    const delegate = {
      target: { environmentId, projectId: projects[0].id },
      task: "simple remote task",
      title: "Remote task",
      mode: "wait",
      timeoutMs: 6500,
      clientRequestId: "remote-test",
    };
    await call("delegate_task", { ...delegate, isolation: "worktree" }, true);
    await call("delegate_task", { ...delegate, runtimeMode: "full-access" }, true);
    const child = await call("delegate_task", delegate);
    assert.equal(child.status, "completed");
    assert.equal(child.childThreadId, null);
    assert.equal(child.remoteChild.environmentId, environmentId);
    assert.equal(child.summary, "안녕하세요 🌎");
    assert.equal((await call("delegate_task", delegate)).taskId, child.taskId);
    assert.equal((await call("task_status", { taskId: child.taskId })).summary, child.summary);
    await call("delegate_task", { ...delegate, task: "conflict" }, true);
    const pending = await call("delegate_task", {
      ...delegate,
      task: "pause child",
      clientRequestId: "remote-cancel",
      title: "Cancel me",
    });
    assert.equal(pending.hasPendingQuestion, true);
    assert.equal(
      (await call("task_cancel", { taskId: pending.taskId })).status,
      "cancel_requested",
    );
    assert.equal((await call("task_status", { taskId: pending.taskId })).status, "cancelled");
    const more = {
      environmentId,
      threadId: child.remoteChild.threadId,
      message: "remote follow up",
      clientRequestId: "follow",
    };
    const follow = await call("t3_thread_send", more);
    assert.ok(follow.taskId);
    assert.equal((await call("t3_thread_send", more)).taskId, follow.taskId);
    await call("t3_environment_unlink", { environmentId }, true);
    return;
  }
  if (prompt === "mcp-link-card") {
    const ask = {
      hint: "lab",
      reason: "Move this task",
      requestedAccess: "approval-required",
      clientRequestId: "ask",
    };
    const pending = await call("t3_environment_link", ask);
    assert.equal(pending.status, "pending");
    assert.deepEqual(await call("t3_environment_link", ask), pending);
    return;
  }
  if (prompt === "mcp-move") {
    assert.equal((await call("t3_worktree_status")).attached, false);
    await call("t3_worktree_handoff", {
      branch: "t3-test/continue",
      startFromOrigin: false,
      runSetupScript: false,
      continuationPrompt: "worktree continuation",
    });
    return;
  }
  if (prompt === "mcp-feedback") {
    const report = {
      subject: "t3_thread_read",
      kind: "confusing",
      expected: "a@b.example",
      actual: "See /private/test/note",
      workaround: "",
      turns: 1,
    };
    await call("t3_feedback", report, true);
    assert.equal(
      (await call("t3_feedback", { ...report, userRequested: true })).status,
      "awaiting_approval",
    );
    return;
  }
  if (prompt === "mcp-secret") {
    const { readFileSync, statSync } = await import("node:fs");
    const request = { label: "Token", reason: "Fixture", timeoutMs: 6000 };
    const saved = await call("request_secret", { ...request, clientRequestId: "asked" });
    assert.equal(saved.status, "saved");
    assert.ok(saved.secretRef);
    assert.equal(
      (await call("request_secret", { ...request, clientRequestId: "asked" })).secretRef,
      saved.secretRef,
    );
    assert.equal(
      (await call("request_secret", { ...request, label: "Decline" })).status,
      "declined",
    );
    const fields = [
      { name: "login", label: "Email", secret: false },
      { name: "password", label: "Password" },
    ];
    const delivered = await call("request_secret", {
      ...request,
      label: "Private files",
      delivery: "file",
      fields,
    });
    assert.equal(statSync(delivered.files.password).mode & 0o077, 0);
    assert.equal(readFileSync(delivered.files.password, "utf8"), "only-files-example");
    assert.equal(
      (await call("request_secret", { ...request, label: "Never answer", timeoutMs: 1000 })).status,
      "timed_out",
    );
    await call(
      "request_secret",
      { ...request, delivery: "file", value: "not in the prompt" },
      true,
    );
    return;
  }
  if (prompt === "mcp-forge") {
    const pr = { number: 7 };
    const url = "https://github.com/sample/test/pull/7";
    assert.equal((await call("list_issues")).issues[0].displayKey, "#42");
    assert.equal((await call("read_issue", { key: "#42" })).title, "한글 이슈");
    await call("comment_on_issue", { key: "42", body: "offline" });
    await call("link_issue", { key: "42" });
    assert.equal((await call("list_thread_issues")).issues[0].key, "42");
    await call("unlink_issue", { key: "42" });
    assert.equal((await call("pull_request_list")).pullRequests[0].number, 7);
    const detail = await call("pull_request_read", {
      ...pr,
      include: ["checks", "diff", "body", "comments", "threads"],
    });
    assert.equal(detail.checks.pending, 1);
    assert.match(detail.diff.patch, /src\/test.rs/);
    assert.equal(detail.conversation.reviewThreads[0].comments[0].body, "comment");
    assert.equal((await call("ci_logs", { ...pr, tailLines: 1 })).checks[0].log.trim(), "failure");
    assert.equal((await call("ci_rerun", pr)).checks[0].rerun, true);
    await call("pull_request_review", { ...pr, verdict: "approve" }, true);
    await call("pull_request_merge", { ...pr, expectedHeadSha: "b".repeat(40) }, true);
    await call("pull_request_review", {
      ...pr,
      verdict: "comment",
      expectedHeadSha: detail.headSha,
      comments: [{ path: "src/test.rs", line: 3, body: "inline" }],
    });
    assert.equal((await call("link_pull_requests", { urls: [url, url] })).linkedCount, 1);
    assert.equal((await call("watch_pull_request", { url })).watching, true);
    assert.equal((await call("list_thread_pull_requests")).pullRequests[0].watching, true);
    assert.equal((await call("unwatch_pull_request", { url })).wasWatching, true);
    await call("unlink_pull_request", { url });
    const open = { title: "Fixture PR", body: "Read this", head: "test-agent", base: "main" };
    await call("pull_request_create", { ...open, private: true }, true);
    const created = await call("pull_request_create", open);
    assert.equal(created.created, true);
    assert.equal(created.number, 8);
    return;
  }
  if (prompt === "mcp-stop" || prompt === "mcp-async") {
    const input = { task: prompt === "mcp-stop" ? "pause child" : "complete child", mode: "async" };
    const child = await call("delegate_task", input);
    const state = await call("t3_thread_wait", { threadId: child.childThreadId, timeoutMs: 6500 });
    if (prompt === "mcp-stop") assert.ok(state.needsInput);
    else assert.equal(state.status, "completed");
    return;
  }
  assert.equal((await call("t3_thread_read", { threadId: parent })).thread.title, "mcp-test");
  await call("t3_thread_update", { action: "rename", title: "tool-tested" });
  await call("t3_environment_preferences_update", { enableProviderUpdateChecks: false }, true);
  await call("delegate_task", { task: "no elevated runs", runtimeMode: "full-access" }, true);
  const input = {
    task: "child question",
    title: "fixture child",
    mode: "wait",
    clientRequestId: "unique-child",
    timeoutMs: 6500,
  };
  const child = await call("delegate_task", input);
  assert.equal(child.status, "completed");
  assert.equal(child.summary, "안녕하세요 🌎");
  assert.equal((await call("delegate_task", input)).taskId, child.taskId);
  assert.equal((await call("task_status", { taskId: child.taskId })).summary, child.summary);
  assert.equal(
    (await call("t3_thread_read", { threadId: child.childThreadId })).thread.parentThreadId,
    parent,
  );
  assert.equal(
    (await call("t3_thread_wait", { threadId: child.childThreadId })).status,
    "completed",
  );
  const upload = { type: "file", name: "example.txt", mimeType: "text/plain", sizeBytes: 4 };
  const grant = await call("t3_attachment_prepare_upload", { upload });
  const put = () => fetch(grant.uploadUrl, { method: "POST", body: "test" });
  assert.equal((await put()).status, 204);
  assert.equal((await put()).status, 404);
  const send = {
    threadId: child.childThreadId,
    message: "file",
    attachments: [{ ...upload, id: grant.attachmentId }],
  };
  const receipt = await call("t3_thread_send_attachments", send);
  assert.equal(receipt.delivery, "started");
  await call("t3_attachment_discard", { attachmentId: grant.attachmentId }, true);
  await call("t3_thread_send_attachments", send, true);
  assert.equal(
    (await call("t3_thread_wait", { threadId: child.childThreadId, runId: receipt.runId })).status,
    "completed",
  );
  const drop = await call("t3_attachment_prepare_upload", { upload });
  await call("t3_attachment_discard", { attachmentId: drop.attachmentId });
  assert.equal((await fetch(drop.uploadUrl, { method: "POST", body: "test" })).status, 404);
}
