import type { NextConfig } from "next";

const config: NextConfig = {
  reactStrictMode: true,
  // Next 16 writes an AGENTS.md into the project by default; this repo does not want one.
  agentRules: false,
  // The dev server is usually opened as 127.0.0.1 next to the local validator.
  allowedDevOrigins: ["127.0.0.1"],
};

export default config;
