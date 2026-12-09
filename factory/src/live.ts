import { getCloudAgent, launchCloudAgent } from "@grok/agent-sdk/extensions/cursor-cloud-agents";
import type { CloudAgentStatus } from "@grok/agent-sdk/extensions/cursor-cloud-agents";
import type { HostContext, HostKvApi, JsonValue, ToolContext } from "@grok/agent-sdk";
import type { Config } from "./config.js";
import type { CloudLauncher, Kv } from "./cloud.js";

export function hostKv(kv: HostKvApi): Kv {
  return {
    get(key) {
      return kv.get(key);
    },
    put(key, value) {
      return kv.put(key, value as unknown as JsonValue);
    },
  };
}

function launchContext(host: HostContext, name: string, number: number, appConfig: Config): ToolContext {
  return {
    session: {
      id: `factory-${name}-${number}`,
      channelId: "github",
      mode: "task",
      auth: null,
      continuationKey: `github-pr:${appConfig.owner}/${appConfig.repo}#${number}`,
    },
    host,
  } as ToolContext;
}

function mappedStatus(status: CloudAgentStatus): "running" | "finished" | "failed" {
  if (status === "finished") {
    return "finished";
  }
  if (status === "error" || status === "expired") {
    return "failed";
  }
  return "running";
}

export function launcherFor(host: HostContext, name: string, number: number, appConfig: Config): CloudLauncher {
  const ctx = launchContext(host, name, number, appConfig);
  return {
    async launch(input) {
      const launched = await launchCloudAgent(ctx, {
        agentId: input.agentId,
        prompt: input.prompt,
        name: input.key,
        model: { id: input.model, params: [{ id: appConfig.effortParam, value: input.effort }] },
        cloud: {
          repos: [
            {
              url: `https://github.com/${appConfig.owner}/${appConfig.repo}`,
              startingRef: input.startingRef,
            },
          ],
          workOnCurrentBranch: input.pushToStartingRef,
          autoCreatePR: false,
          skipReviewerRequest: true,
        },
      });
      return { url: launched.url };
    },
    async get(agentId) {
      const info = await getCloudAgent(agentId);
      const status = mappedStatus(info.status);
      return { status, result: info.result, url: info.url };
    },
  };
}
