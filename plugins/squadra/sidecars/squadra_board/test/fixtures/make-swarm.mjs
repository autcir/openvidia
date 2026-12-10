import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

export const COORD_ID = '11111111-1111-4111-8111-111111111111';
export const CONV_ID = COORD_ID;

export function makeSwarm(dir) {
  const swarmDir = join(dir, 'brain', COORD_ID, '.system_generated', 'swarm');
  mkdirSync(swarmDir, { recursive: true });

  const members = {
    coordinator: {
      conversation_id: COORD_ID,
      model: 'openvidia/nvidia/nemotron-3.5-super-vl-120b-a12b',
      role: 'coordinator',
      wake_mode: 'mentions',
      wait_since: null,
      last_read_seq: 12,
      last_nudged_seq: 0,
      last_park_blocked_seq: 0,
      killed: false,
    },
    coder: {
      conversation_id: '22222222-2222-4222-8222-222222222222',
      model: 'openvidia/nvidia/nemotron-3.5-super-vl-120b-a12b',
      role: 'worker',
      wake_mode: 'mentions',
      wait_since: '2026-05-08T10:00:00Z',
      last_read_seq: 10,
      last_nudged_seq: 0,
      last_park_blocked_seq: 0,
      killed: false,
    },
    reviewer: {
      conversation_id: '33333333-3333-4333-8333-333333333333',
      model: 'openai/gpt-5.4',
      role: 'worker',
      wake_mode: 'all',
      wait_since: '2026-05-08T10:01:00Z',
      last_read_seq: 11,
      last_nudged_seq: 0,
      last_park_blocked_seq: 0,
      killed: false,
    },
    thinker: {
      conversation_id: '44444444-4444-4444-8444-444444444444',
      model: 'anthropic/claude-sonnet-4-6',
      role: 'worker',
      wake_mode: 'mentions',
      wait_since: '2026-05-08T10:02:00Z',
      last_read_seq: 9,
      last_nudged_seq: 0,
      last_park_blocked_seq: 0,
      killed: false,
    },
  };

  writeFileSync(join(swarmDir, 'members.json'), JSON.stringify({
    title: 'WSIDE2 fixture swarm',
    members,
  }, null, 2));

  const now = Date.parse('2026-05-08T10:00:00Z');
  const lines = [
    { seq: 1, agent: 'coordinator', time: new Date(now).toISOString(), text: 'assign @coder implement the standalone Squadra container when no swarm is active.' },
    { seq: 2, agent: 'coordinator', time: new Date(now + 60000).toISOString(), text: 'assign @reviewer check the empty-state layout at 460px and 360px widths.' },
    { seq: 3, agent: 'coordinator', time: new Date(now + 120000).toISOString(), text: 'assign @thinker verify the tab state survives moving between board and standalone homes.' },
    { seq: 4, agent: 'coder', time: new Date(now + 180000).toISOString(), text: '[done] Added MutationObserver on #loading #board #empty and reparented Squadra tabs.' },
    { seq: 5, agent: 'reviewer', time: new Date(now + 240000).toISOString(), text: 'I am checking the 460px layout now. The native tabs wrap badly when there are 8 tabs.' },
    { seq: 6, agent: 'thinker', time: new Date(now + 300000).toISOString(), text: '[blocked] Need confirmation: should the last Squadra tab stay selected after the board reappears?' },
    { seq: 7, agent: 'coordinator', time: new Date(now + 360000).toISOString(), text: '@thinker yes, keep the last selected Squadra tab across the move. In empty view default to Bench.' },
    { seq: 8, agent: 'thinker', time: new Date(now + 420000).toISOString(), text: '[done] Confirmed: last selected tab is preserved; empty view defaults to Bench.' },
    { seq: 9, agent: 'coder', time: new Date(now + 480000).toISOString(), text: 'Working on CSS: making #empty compact and letting squadra-standalone fill the rest.' },
    { seq: 10, agent: 'reviewer', time: new Date(now + 540000).toISOString(), text: '[done] Horizontal scroll on .tabs prevents wrapping; page scrollWidth stays within innerWidth.' },
    { seq: 11, agent: 'coder', time: new Date(now + 600000).toISOString(), text: '[done] Moved sections by reparenting, no clones. IDs remain unique and state is kept.' },
    { seq: 12, agent: 'coordinator', time: new Date(now + 660000).toISOString(), text: 'All tasks done. Please capture screenshots for empty and swarm states.' },
  ];

  writeFileSync(join(swarmDir, 'board.jsonl'), lines.map((l) => JSON.stringify(l)).join('\n') + '\n');
  return { coordinatorId: COORD_ID };
}
