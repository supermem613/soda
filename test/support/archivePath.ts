import path from "node:path";

export function changeArchivePath(repo: { home: string }, name = "change.dpk") {
  return path.join(repo.home, name);
}
