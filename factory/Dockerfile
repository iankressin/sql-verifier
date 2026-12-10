FROM node:24.24.0-bookworm-slim

ENV NODE_ENV=production
ENV AGENT_SERVE_CONFIG_DIR=/login
ENV AGENT_SERVE_NO_UPDATE_CHECK=1

WORKDIR /factory

COPY package.json package-lock.json ./
RUN npm ci --omit=dev

COPY tsconfig.json ./
COPY bot ./bot
COPY prompts ./prompts
COPY src ./src

RUN install -d -o node -g node /state
USER node

CMD ["node", "node_modules/@grok/agent-sdk/dist/bin/agent-serve.js", "serve", "--dir", ".", "--port", "3917", "--state-root", "/state", "--no-playground", "--no-docs", "--cursor-events", "--repo", "iankressin/sqlws"]
