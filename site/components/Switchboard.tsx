'use client'

import { useCallback, useEffect, useState } from 'react'
import { CopyButton } from '@/components/CopyButton'
import { REPO } from '@/lib/nav'

const TOOLS = ['Codex', 'Claude Code', 'OpenCode']

/** What a cord can reach. `id` is what the tool writes in its request. */
const LINES = [
  { name: 'Nemotron 3.5', provider: 'NVIDIA NIM', id: 'nvidia/nemotron-3.5-lightning-30b-a3b' },
  { name: 'Kimi K3.1', provider: 'NVIDIA NIM', id: 'moonshotai/kimi-k3.1-pro' },
  { name: 'GLM 5.3', provider: 'NVIDIA NIM', id: 'z-ai/glm-5.3-flash' },
  { name: 'OpenRouter', provider: 'any of its models', id: 'on-opr/<model>' },
  { name: 'TokenRouter', provider: 'any of its models', id: 'on-tkr/<model>' },
  { name: 'Experiential', provider: 'any of its models', id: 'on-exp/<model>' },
]
const KEYS = [0, 1, 2, 3]
const START = { plugged: [2, 1, 3], out: [] as number[] }
const BOARD = JSON.stringify({ tools: TOOLS, lines: LINES, title: 'OpenVidia', address: 'localhost:1919' })

export function Switchboard() {
  const [plugged, setPlugged] = useState(START.plugged)
  const [out, setOut] = useState(START.out)
  const [tool, setTool] = useState(0)

  const plug = useCallback((line: number) => setPlugged((now) => now.map((was, i) => (i === tool ? line : was))), [tool])
  const turn = useCallback((key: number) => setOut((now) => (now.includes(key) ? now.filter((k) => k !== key) : [...now, key])), [])

  useEffect(() => {
    dispatchEvent(new CustomEvent('switchboard:state', { detail: { plugged, out } }))
  }, [plugged, out])

  useEffect(() => {
    const onPick = (event: Event) => {
      const { kind, index } = (event as CustomEvent<{ kind: 'line' | 'key'; index: number }>).detail
      if (kind === 'line') plug(index)
      else turn(index)
    }
    addEventListener('switchboard:pick', onPick)
    return () => removeEventListener('switchboard:pick', onPick)
  }, [plug, turn])

  // The room is an extra: the words, the buttons and the photograph are already on the page.
  useEffect(() => {
    const stage = document.querySelector('.stage')
    const root = document.documentElement
    const watch = new IntersectionObserver((entries) => root.toggleAttribute('data-on-stage', entries.some((entry) => entry.isIntersecting)), { rootMargin: '0px 0px -92% 0px' })
    if (stage) watch.observe(stage)
    const saving = (navigator as Navigator & { connection?: { saveData?: boolean } }).connection?.saveData
    if (!saving && !document.querySelector('script[data-scene]')) {
      const script = document.createElement('script')
      script.src = '/scene/switchboard.js'
      script.async = true
      script.dataset.scene = ''
      document.body.appendChild(script)
    }
    return () => watch.disconnect()
  }, [])

  const line = LINES[plugged[tool] ?? 0]!
  const key = KEYS.find((k) => !out.includes(k))
  const answer = (
    <p className="on-line" data-lost={key === undefined || undefined}>
      <i aria-hidden="true" />
      <span>
        {key === undefined
          ? `${TOOLS[tool]} gets a clear error: no key is left.`
          : `${TOOLS[tool]} is talking to ${line.name}, with key ${key + 1}.`}
      </span>
    </p>
  )

  return (
    <div className="stage">
      <div className="stage-view" aria-hidden="true">
        <div className="stage-pin">
          <picture>
            <source media="(max-aspect-ratio: 6/5)" srcSet="/scene/still-tall.webp" />
            <img src="/scene/still.webp" alt="" fetchPriority="high" />
          </picture>
          <canvas id="scene" data-board={BOARD} data-state={JSON.stringify(START)} />
        </div>
      </div>

      <section className="stop" id="top" data-station="board" data-pass>
        <div className="stop-in" data-pass>
          <div className="words">
            <h1>Plug your coding tools into any model.</h1>
            <p>
              OpenVidia runs on your computer. Codex, Claude Code and OpenCode call one local address, and it passes each
              request to the model you name, with a key that works.
            </p>
            <div className="cta-row">
              <a className="btn primary" href="#start">
                Install OpenVidia
              </a>
              <a className="btn secondary" href={REPO} target="_blank" rel="noreferrer">
                View on GitHub
              </a>
            </div>
            <div className="endpoint-row">
              <code>http://localhost:1919/v1</code>
              <CopyButton text="http://localhost:1919/v1" />
            </div>
          </div>
        </div>
      </section>

      <section className="stop" id="models" data-station="cords" data-pass>
        <div className="stop-in" data-pass>
          <div className="words">
            <h2>Move a cord to change the model.</h2>
            <p>The tool stays as it is. Only the name of the model in the request changes. Pick a tool, then a socket.</p>
            <div className="picks" role="group" aria-label="Tool">
              {TOOLS.map((name, i) => (
                <button key={name} type="button" aria-pressed={i === tool} onClick={() => setTool(i)}>
                  {name}
                </button>
              ))}
            </div>
            <div className="picks sockets" role="group" aria-label={`Model for ${TOOLS[tool]}`}>
              {LINES.map((item, i) => (
                <button key={item.name} type="button" aria-pressed={i === plugged[tool]} onClick={() => plug(i)}>
                  <b>{item.name}</b>
                  <span>{item.provider}</span>
                </button>
              ))}
            </div>
            {answer}
            <code className="request">{`"model": "${line.id}"`}</code>
          </div>
        </div>
      </section>

      <section className="stop" id="keys" data-station="keys" data-pass>
        <div className="stop-in" data-pass>
          <div className="words">
            <h2>Take a key out. The next one answers.</h2>
            <p>
              A key that is refused or has reached its limit rests for a while, and your request goes on with another. Your
              tool does not notice. Try with these four.
            </p>
            <div className="picks locks" role="group" aria-label="Keys in the board">
              {KEYS.map((k) => (
                <button key={k} type="button" aria-pressed={!out.includes(k)} onClick={() => turn(k)}>
                  {out.includes(k) ? `Put key ${k + 1} back` : `Take key ${k + 1} out`}
                </button>
              ))}
            </div>
            <div aria-live="polite">{answer}</div>
            <p className="aside">This board is a drawing and calls no model. In OpenVidia each provider has its own keys, and they stay on your computer.</p>
          </div>
        </div>
      </section>
    </div>
  )
}
