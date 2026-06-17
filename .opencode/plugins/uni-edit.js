import fs from "fs";
import path from "path";
import { fileURLToPath } from "url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, "../..");
const skillsDir = path.join(repoRoot, "skills");
const skillPath = path.join(skillsDir, "using-uni-edit", "SKILL.md");

function stripFrontmatter(content) {
  const match = content.match(/^---\n[\s\S]*?\n---\n([\s\S]*)$/);
  return match ? match[1] : content;
}

export const UniEditPlugin = async () => ({
  config: async (config) => {
    config.skills = config.skills || {};
    config.skills.paths = config.skills.paths || [];
    if (!config.skills.paths.includes(skillsDir)) {
      config.skills.paths.push(skillsDir);
    }
  },
  "experimental.chat.system.transform": async (_input, output) => {
    if (!fs.existsSync(skillPath)) {
      return;
    }

    const content = stripFrontmatter(fs.readFileSync(skillPath, "utf8"));
    (output.system ||= []).push(
      `<EXTREMELY_IMPORTANT>
You are working in a repository that uses uni-edit.

The using-uni-edit skill is already loaded below. Do not load it again.

${content}
</EXTREMELY_IMPORTANT>`
    );
  },
});
