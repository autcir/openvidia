/*
  The request path as a responsive diagram: three nodes with their own text
  at real type sizes, joined by arrows that turn with the layout. No ASCII
  grid and no canvas, so a phone gets the same diagram a desktop gets.
*/
const Arrow = () => (
  <svg viewBox="0 0 64 24" className="flow-arrow" aria-hidden="true" focusable="false">
    <path d="M2 12h56" stroke="currentColor" strokeWidth="1.5" strokeDasharray="4 4" />
    <path d="M56 6l7 6-7 6" fill="none" stroke="currentColor" strokeWidth="1.5" />
  </svg>
)

export function FlowDiagram() {
  return (
    <figure className="flow">
      <ol className="flow-track">
        <li className="flow-node">
          <span className="flow-kicker">01 · client</span>
          <strong>Your tools</strong>
          <span className="flow-copy">OpenCode, Codex CLI, Claude Code, any OpenAI-compatible client.</span>
        </li>
        <li className="flow-link" aria-hidden="true">
          <Arrow />
          <span className="flow-link-label">one URL</span>
        </li>
        <li className="flow-node flow-hub">
          <span className="flow-kicker">02 · proxy</span>
          <strong>OpenVidia</strong>
          <code className="flow-code">localhost:1919/v1</code>
          <ul className="flow-chips">
            <li>route</li>
            <li>provider pools</li>
            <li>breaker</li>
            <li>timeouts</li>
          </ul>
        </li>
        <li className="flow-link" aria-hidden="true">
          <Arrow />
          <span className="flow-link-label">picks a provider key</span>
        </li>
        <li className="flow-node">
          <span className="flow-kicker">03 · upstream</span>
          <strong>NIM · OpenRouter · TokenRouter · Experiential · OpenCode Zen</strong>
          <span className="flow-copy">One pool, breaker and catalog per provider behind the local proxy.</span>
        </li>
      </ol>
      <figcaption className="flow-caption">
        Four routes share the endpoint: <code>chat/completions</code>, <code>responses</code>,{' '}
        <code>messages</code> and <code>models</code>. Output already sent to a client is never
        replayed.
      </figcaption>
    </figure>
  )
}
