import helpMarkdown from "../../../docs/HELP_051.md?raw";
import { parseHelpDocument } from "./help-document-parser";
export { parseHelpDocument } from "./help-document-parser";

export const helpTopics = parseHelpDocument(helpMarkdown);
