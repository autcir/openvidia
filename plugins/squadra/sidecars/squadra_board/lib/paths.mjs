import { existsSync } from 'node:fs';
import { join } from 'node:path';

export function nativeBoardDir(env = process.env, home = '') {
  const candidates = [];
  if (env.SQUADRA_NATIVE_BOARD_DIR) {
    candidates.push(env.SQUADRA_NATIVE_BOARD_DIR);
  }
  if (home) {
    candidates.push(join(home, '.gemini', 'antigravity', 'builtin', 'plugins', 'swarm', 'sidecars', 'swarm_board'));
  }
  if (env.ANTIGRAVITY_EXECUTABLE_DATA_DIR) {
    candidates.push(join(env.ANTIGRAVITY_EXECUTABLE_DATA_DIR, 'builtin', 'plugins', 'swarm', 'sidecars', 'swarm_board'));
  }
  for (const dir of candidates) {
    if (dir && existsSync(join(dir, 'main.mjs'))) {
      return dir;
    }
  }
  return null;
}
