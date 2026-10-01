const marker = "PHASE22_CHILD_METRICS_JSON=";

process.on("exit", () => {
  const usage = process.resourceUsage();
  const memoryUsage = process.memoryUsage();
  process.stderr.write(
    `${marker}${JSON.stringify({
      maxRSS: usage.maxRSS,
      memoryUsage,
    })}\n`,
  );
});
