# AI skills for Keldryon

Use `skills-en.zip` from the [same release](packages.md) as your server. Replace installed copies explicitly.

Each skill is a small Markdown playbook for a coding agent working with your local checkout. Review it before installation. It contains no executable installer and grants no access to servers or accounts.

## Choose a skill

- [Local setup](../skills/keldryon-start/SKILL.md) helps you compile the server and verify room isolation.
- [Connect an SDK](../skills/keldryon-sdk/SKILL.md) guides Lua, Go, Rust, TypeScript and Godot clients through rooms, saves and recovery.
- [TypeScript](../skills/keldryon-typescript/SKILL.md) helps you connect guest sockets or use authenticated RPCs.
- [Unity](../skills/keldryon-unity/SKILL.md) installs the C# package and checks a match against Godot.
- [Godot](../skills/keldryon-godot/SKILL.md) walks through the two-player scene and engine checks.
- [Game servers](../skills/keldryon-arena/SKILL.md) covers race simulation, seat admission and match settlement.

## Download a bundle

Choose English or Russian on the [skills page](https://10kkyvl.github.io/keldryon/skills/) before downloading the ZIP. Each archive includes the selected language as `SKILL.md` in each skill folder. Extract only the folders you want. Review local changes before replacing an installed copy.

## Install from a checkout

Run from the [Keldryon repository](install.md). For agents that discover project skills in `.agents/skills`, copy one folder with its original name. The example skips existing files.

```sh
mkdir -p .agents/skills
cp -Rn skills/keldryon-start .agents/skills/
```

For another project, use its skills directory as the destination. For other agents, use the directory that tool supports or attach the chosen SKILL.md as context. Reload the agent and check that it lists the skill. If your assistant supports explicit skill names, try this prompt.

```text
Use keldryon-start to run the three-client room demo.
Explain which client is isolated and verify cleanup.
```

Keep the Keldryon checkout available. The skills reference source files and commands there. Never paste login secrets or real player data into a prompt.

## Update

The site rebuilds the downloadable skills from the public repository. An installed copy remains local. After updating your checkout, compare the selected folder with the installed one, review the changes and copy the files you want to replace. To uninstall, remove only the folder you installed.
