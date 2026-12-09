import cursorCloudAgents from "@grok/agent-sdk/extensions/cursor-cloud-agents";
import { config } from "../../src/config.js";

export default cursorCloudAgents({
  cloud: {
    repos: [{ url: `https://github.com/${config.owner}/${config.repo}` }],
    autoCreatePR: false,
    skipReviewerRequest: true,
  },
  needsApproval: false,
  watchStops: true,
});
