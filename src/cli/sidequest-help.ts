import { renderCommandHelp, type HelpOutputForm } from "./help-format.js";

export function renderSidequestHelp(output?: HelpOutputForm): string {
  return renderCommandHelp("sidequest", output);
}
