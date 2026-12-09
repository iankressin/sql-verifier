import { defineReminder } from "@grok/agent-sdk/reminders";
import { advance, createPorts } from "../../src/act.js";
import { config } from "../../src/config.js";
import { apiFromOctokit } from "../../src/github.js";
import { hostKv, launcherFor } from "../../src/live.js";

export default defineReminder({
  async run({ args, host }) {
    const name = typeof args.name === "string" ? args.name : "";
    const number = typeof args.number === "number" ? args.number : 0;
    if (name === "") {
      return { action: "stop" };
    }
    const api = apiFromOctokit(await host.github.getOctokit(), config);
    const running = await advance(name, { kind: "tick" }, createPorts({
      api,
      kv: hostKv(host.kv),
      launcher: launcherFor(host, name, number, config),
      config,
    }));
    return running ? { action: "skip" } : { action: "stop" };
  },
});
