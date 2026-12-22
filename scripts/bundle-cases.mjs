// Writes the Mellos Coding cases into <folder> as a few files, each short enough to be read
// whole in one call by any of the agents: agy's read_file returns at most 800 lines.
import { sessionContext } from "../practice/mellos-coding/plugins/mellos-coding/hooks/cases.mjs";

sessionContext({ outputDir: process.argv[2], maxLines: 800 });
