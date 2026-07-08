import { renderCommandHelp, type HelpOutputShape } from "./help-format.js";

export function renderSidequestHelp(output?: HelpOutputShape): string {
  return renderCommandHelp("sidequest", output);
}
