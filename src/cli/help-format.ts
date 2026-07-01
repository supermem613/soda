import type { Command } from "commander";
import { COMMAND_ROUTES, type CliRoute } from "./dispatch.js";

const DEFAULT_HELP_WIDTH = 100;
const MIN_HELP_WIDTH = 80;
const MIN_COLUMN_WIDTH = 68;
const COLUMN_GAP = "  |  ";

interface HelpCommand {
  name: string;
  usage: string;
  summary: string;
}

interface HelpGroup {
  route: CliRoute | "main";
  title: string;
}

interface HelpLayout {
  width: number;
  columns: number;
}

interface OutputShape {
  columns?: number;
  isTTY?: boolean;
}

interface CommandLine {
  text: string;
  kind: "command" | "summary";
}

const GROUPS: HelpGroup[] = [
  { route: "worktree", title: "Workspace" },
  { route: "change", title: "Changelists" },
  { route: "repo", title: "Branches and sync" },
  { route: "history", title: "History and files" },
  { route: "artifacts", title: "Artifacts" },
  { route: "sidequest", title: "Sidequests" },
  { route: "meta", title: "Setup and help" },
  { route: "main", title: "Other" },
];

const ANSI = {
  reset: "\u001b[0m",
  bold: "\u001b[1m",
  cyan: "\u001b[36m",
  yellow: "\u001b[33m",
};

function shouldStyleHelp(output: OutputShape): boolean {
  return output.isTTY === true;
}

function style(text: string, open: string, output: OutputShape): string {
  return shouldStyleHelp(output) ? `${open}${text}${ANSI.reset}` : text;
}

function styleSection(text: string, output: OutputShape): string {
  return style(text, `${ANSI.bold}${ANSI.cyan}`, output);
}

function styleCommand(text: string, output: OutputShape): string {
  return style(text, `${ANSI.bold}${ANSI.yellow}`, output);
}

function helpLayout(output: OutputShape): HelpLayout {
  const columns = output.columns;
  if (typeof columns === "number" && Number.isFinite(columns)) {
    const width = Math.max(MIN_HELP_WIDTH, Math.floor(columns));
    return {
      width,
      columns: Math.max(1, Math.floor((width - 2 + COLUMN_GAP.length) / (MIN_COLUMN_WIDTH + COLUMN_GAP.length))),
    };
  }
  return { width: DEFAULT_HELP_WIDTH, columns: 1 };
}

function commandUsage(command: Command): string {
  const usage = command.usage();
  return usage ? `${command.name()} ${usage}` : command.name();
}

function commandGroup(command: HelpCommand): CliRoute | "main" {
  if (command.name === "help") {
    return "meta";
  }
  return COMMAND_ROUTES.get(command.name) ?? "main";
}

function wrapWords(text: string, width: number): string[] {
  const words = text.split(/\s+/).filter(Boolean);
  const lines: string[] = [];
  let current = "";

  for (const word of words) {
    if (current.length === 0) {
      current = word;
    } else if (current.length + 1 + word.length <= width) {
      current = `${current} ${word}`;
    } else {
      lines.push(current);
      current = word;
    }
  }

  if (current.length > 0) {
    lines.push(current);
  }

  return lines.length > 0 ? lines : [""];
}

function padLine(line: string, width: number): string {
  return line.length >= width ? line : line.padEnd(width);
}

function formatSectionTitle(title: string, output: OutputShape): string {
  return styleSection(`== ${title} ==`, output);
}

function commandCard(command: HelpCommand, width: number): CommandLine[] {
  const usageWidth = Math.max(1, width - 2);
  const summaryWidth = Math.max(1, width - 4);
  const usageLines = wrapWords(command.usage, usageWidth);
  const summaryLines = wrapWords(command.summary, summaryWidth);

  return [
    { text: `- ${usageLines[0]}`, kind: "command" },
    ...usageLines.slice(1).map((line) => ({ text: `  ${line}`, kind: "command" as const })),
    ...summaryLines.map((line) => ({ text: `  ${line}`, kind: "summary" as const })),
  ];
}

function renderCellLine(line: CommandLine, width: number, output: OutputShape): string {
  if (line.kind === "command") {
    return `${styleCommand(line.text, output)}${" ".repeat(Math.max(0, width - line.text.length))}`;
  }
  return padLine(line.text, width);
}

function commandGrid(commands: HelpCommand[], layout: HelpLayout, output: OutputShape): string[] {
  const columns = Math.min(layout.columns, commands.length);
  const width = layout.width;
  const cellWidth = Math.floor((width - 2 - COLUMN_GAP.length * (columns - 1)) / columns);
  const lines: string[] = [];

  for (let index = 0; index < commands.length; index += columns) {
    const rowCards = commands
      .slice(index, index + columns)
      .map((command) => commandCard(command, cellWidth));
    const rowHeight = Math.max(...rowCards.map((card) => card.length));

    for (let lineIndex = 0; lineIndex < rowHeight; lineIndex++) {
      const cells = rowCards.map((card) => card[lineIndex]);
      while (cells[cells.length - 1] === undefined) {
        cells.pop();
      }
      const row = cells
        .map((line) => line === undefined ? "".padEnd(cellWidth) : renderCellLine(line, cellWidth, output))
        .join(COLUMN_GAP)
        .trimEnd();
      lines.push(`  ${row}`);
    }

    if (index + columns < commands.length) {
      lines.push("");
    }
  }

  return lines;
}

export function formatTopLevelHelp(program: Command, output: OutputShape = process.stderr): string {
  const layout = helpLayout(output);
  const commands = program.commands
    .map((command) => ({
      name: command.name(),
      usage: commandUsage(command),
      summary: command.description(),
    }))
    .sort((a, b) => a.name.localeCompare(b.name));
  const lines = [
    "Usage:",
    "  sd [options] [command]",
    "  sd help [command]",
    "",
    program.description(),
    "",
    "Options:",
    "  -V, --version   output the version number",
    "  -h, --help      display help for command",
    "",
    "Commands:",
  ];

  for (const group of GROUPS) {
    const groupCommands = commands.filter((command) => commandGroup(command) === group.route);
    if (groupCommands.length === 0) {
      continue;
    }

    lines.push("", `  ${formatSectionTitle(group.title, output)}`, ...commandGrid(groupCommands, layout, output));
  }

  lines.push("", "Run 'sd help <command>' for details on a command.");
  return `${lines.join("\n")}\n`;
}
