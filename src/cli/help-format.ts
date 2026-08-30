import type { Command } from "commander";
import { COMMAND_ROUTES, type CliRoute } from "./dispatch.js";
import { commandSpecs, type CommandSpec, type HelpArgumentSpec, type HelpExitCodeSpec, type HelpExampleSpec, type HelpSeeAlsoSpec } from "../registry.js";
import { isRuntimeNumber, isRuntimeString } from "../domain/runtime-type.js";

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

export interface HelpOutputForm {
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

function shouldStyleHelp(output: HelpOutputForm): boolean {
  return output.isTTY === true;
}

function style(text: string, open: string, output: HelpOutputForm): string {
  return shouldStyleHelp(output) ? `${open}${text}${ANSI.reset}` : text;
}

function styleSection(text: string, output: HelpOutputForm): string {
  return style(text, `${ANSI.bold}${ANSI.cyan}`, output);
}

function styleCommand(text: string, output: HelpOutputForm): string {
  return style(text, `${ANSI.bold}${ANSI.yellow}`, output);
}

function helpLayout(output: HelpOutputForm): HelpLayout {
  const columns = output.columns;
  if (isRuntimeNumber(columns) && Number.isFinite(columns)) {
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

function formatSectionTitle(title: string, output: HelpOutputForm): string {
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

function renderCellLine(line: CommandLine, width: number, output: HelpOutputForm): string {
  if (line.kind === "command") {
    return `${styleCommand(line.text, output)}${" ".repeat(Math.max(0, width - line.text.length))}`;
  }
  return padLine(line.text, width);
}

function commandGrid(commands: HelpCommand[], layout: HelpLayout, output: HelpOutputForm): string[] {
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

function findCommandSpec(commandName: string): CommandSpec | undefined {
  return commandSpecs.find((spec) => spec.path.join(" ") === commandName);
}

function helpArguments(spec?: CommandSpec): HelpArgumentSpec[] {
  if (spec?.arguments && spec.arguments.length > 0) {
    return spec.arguments;
  }
  return (spec?.input.positionals ?? []).map((positional) => ({
    name: positional.name,
    summary: positional.required ? "Required." : "Optional.",
  }));
}

function helpChildren(commandName: string): CommandSpec[] {
  return commandSpecs.filter((spec) => spec.path.length > 1 && spec.path[0] === commandName);
}

function formatSubcommand(spec: CommandSpec): string[] {
  const name = spec.path.slice(1).join(" ");
  const argumentsSpec = helpArguments(spec);
  const positionals = spec.input.positionals;
  const usageArguments = argumentsSpec.map((argument, index) =>
    positionals[index]?.required ? `<${argument.name}>` : `[${argument.name}]`);
  const usage = [name, ...usageArguments].join(" ");
  const lines = [`- ${usage}: ${spec.summary}`];
  for (const flag of spec.input.flags) {
    lines.push(`  ${formatFlag({ name: flag.name, value: flag.value, summary: flag.summary })}`);
  }
  return lines;
}

function resolveCommandSummary(command: Command, spec?: CommandSpec): string {
  return spec?.description ?? spec?.summary ?? command.description();
}

function formatArgument(argument: HelpArgumentSpec): string {
  return `- ${argument.name}: ${argument.summary}`;
}

function formatFlag(flag: { name: string; value?: string; summary: string }): string {
  const usage = flag.value ? `${flag.name} ${flag.value}` : flag.name;
  return `- ${usage}: ${flag.summary}`;
}

function formatExample(example: string | HelpExampleSpec): string {
  if (isRuntimeString(example)) {
    return `- sd ${example}`;
  }
  return `- ${example.label}: sd ${example.command}`;
}

function exampleCommand(example: string | HelpExampleSpec): string {
  return isRuntimeString(example) ? example : example.command;
}

function formatSeeAlso(link: string | HelpSeeAlsoSpec): string {
  if (isRuntimeString(link)) {
    return `- ${link}`;
  }
  return `- ${link.label}: ${link.command}`;
}

function formatExitCode(exitCode: HelpExitCodeSpec): string {
  return `- ${exitCode.code}: ${exitCode.summary}`;
}

export function resolveHelpOutputForm(output?: HelpOutputForm): HelpOutputForm {
  if (output) {
    return output;
  }
  const stderr = /* SAFETY: asserted as HelpOutputForm. */ process.stderr as HelpOutputForm;
  return {
    columns: stderr.columns,
    isTTY: stderr.isTTY === true,
  };
}

export function renderCommandHelp(commandName: string, output?: HelpOutputForm): string {
  const resolvedOutput = resolveHelpOutputForm(output);
  const spec = findCommandSpec(commandName);
  const lines: string[] = [];
  const argumentsSpec = helpArguments(spec);
  const positionals = spec?.input?.positionals ?? [];
  const usageArguments = argumentsSpec.map((argument, index) =>
    positionals[index]?.required ? `<${argument.name}>` : `[${argument.name}]`);

  lines.push(styleSection("Usage:", resolvedOutput));
  const usageText = spec?.usage ?? [commandName, ...usageArguments].join(" ");
  lines.push(`  sd ${styleCommand(usageText, resolvedOutput)}`);

  const description = spec?.description ?? spec?.summary;
  if (description) {
    lines.push("");
    lines.push(styleSection("Description", resolvedOutput));
    lines.push(description);
  }

  lines.push("");
  lines.push(styleSection("Arguments", resolvedOutput));
  if (argumentsSpec.length > 0) {
    lines.push(...argumentsSpec.map(formatArgument));
  } else {
    lines.push("None.");
  }

  lines.push("");
  lines.push(styleSection("Flags", resolvedOutput));
  const flags = spec?.input?.flags ?? [];
  if (flags.length > 0) {
    lines.push(...flags.map((flag) => formatFlag({ name: flag.name, value: flag.value, summary: flag.summary })));
  } else {
    lines.push("None.");
  }

  const children = helpChildren(commandName);
  if (children.length > 0) {
    lines.push("");
    lines.push(styleSection("Subcommands", resolvedOutput));
    for (const child of children) {
      lines.push(...formatSubcommand(child));
    }
  }

  const labeledExamples = spec?.labeledExamples ?? [];
  const labeledCommands = new Set(labeledExamples.map(exampleCommand));
  const examples = [
    ...labeledExamples,
    ...(spec?.examples ?? []).filter((example) => !labeledCommands.has(example)),
  ];
  if (examples.length > 0) {
    lines.push("");
    lines.push(styleSection("Examples", resolvedOutput));
    lines.push(...examples.map(formatExample));
  }

  const criticalCases = spec?.criticalCases ?? [];
  if (criticalCases.length > 0) {
    lines.push("");
    lines.push(styleSection("Critical cases", resolvedOutput));
    lines.push(...criticalCases.map((entry) => `- ${entry}`));
  }

  const pitfalls = spec?.pitfalls ?? [];
  if (pitfalls.length > 0) {
    lines.push("");
    lines.push(styleSection("Pitfalls", resolvedOutput));
    lines.push(...pitfalls.map((entry) => `- ${entry}`));
  }

  const seeAlso = spec?.seeAlso ?? [];
  if (seeAlso.length > 0) {
    lines.push("");
    lines.push(styleSection("See also", resolvedOutput));
    lines.push(...seeAlso.map(formatSeeAlso));
  }

  const exitCodes = spec?.exitCodes ?? [];
  if (exitCodes.length > 0) {
    lines.push("");
    lines.push(styleSection("Exit codes", resolvedOutput));
    lines.push(...exitCodes.map(formatExitCode));
  }

  return `${lines.join("\n")}\n`;
}

export function formatTopLevelHelp(program: Command, output?: HelpOutputForm): string {
  const resolvedOutput = resolveHelpOutputForm(output);
  const layout = helpLayout(resolvedOutput);
  const commands = program.commands
    .map((command) => ({
      name: command.name(),
      usage: commandUsage(command),
      summary: resolveCommandSummary(command, findCommandSpec(command.name())),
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

    lines.push("", `  ${formatSectionTitle(group.title, resolvedOutput)}`, ...commandGrid(groupCommands, layout, resolvedOutput));
  }

  lines.push("", "Run 'sd help <command>' for details on a command.");
  return `${lines.join("\n")}\n`;
}
