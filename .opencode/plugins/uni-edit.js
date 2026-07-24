import fs from "fs";
import path from "path";
import { fileURLToPath } from "url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, "../..");
const skillsDir = path.join(repoRoot, "skills");
const bootstrapPath = path.join(skillsDir, "using-uni-edit", "BOOTSTRAP.md");

export const UniEditPlugin = async () => ({
  config: async (config) => {
    config.skills = config.skills || {};
    config.skills.paths = config.skills.paths || [];
    if (!config.skills.paths.includes(skillsDir)) {
      config.skills.paths.push(skillsDir);
    }
  },
  "experimental.chat.system.transform": async (_input, output) => {
    if (!fs.existsSync(bootstrapPath)) {
      throw new Error(`uni-edit bootstrap is missing: ${bootstrapPath}`);
    }

    const content = fs.readFileSync(bootstrapPath, "utf8").trim();
    (output.system ||= []).push(
      `<EXTREMELY_IMPORTANT>
${content}
</EXTREMELY_IMPORTANT>`
    );
  },
});
