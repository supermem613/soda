import { defineConfig } from "oxlint";

export default defineConfig({
  // M1 only proves oxlint executes. Default correctness would gate CI before soda bans exist.
  ignorePatterns: ["dist", "node_modules", "tools/oxlint"],
  categories: {
    correctness: "off",
    nursery: "off",
    pedantic: "off",
    perf: "off",
    restriction: "off",
    style: "off",
    suspicious: "off",
  },
});
