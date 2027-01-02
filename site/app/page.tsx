import { CopyButton } from '@/components/CopyButton'
import { DocRail } from '@/components/DocRail'
import { FlowDiagram } from '@/components/FlowDiagram'
import { Switchboard } from '@/components/Switchboard'
import { familyFooter, familyJsonLd } from '@/lib/family-footer'
import { DOCS, PRIVACY, REPO } from '@/lib/nav'

// The version of the release is given at build time, so the install snippet on the public page cannot drift from the release.
const RELEASE = process.env.NEXT_PUBLIC_RELEASE || '4.2.0'
const TARBALL = `openvidia-rs-${RELEASE}-x86_64-unknown-linux-gnu`
const BASE = `https://github.com/autcir/openvidia-harness/releases/download/v${RELEASE}`

const ONE_LINE = `curl -fsSL https://raw.githubusercontent.com/autcir/openvidia-harness/main/scripts/get.sh | sh
openvidia-rs setup`

const INSTALL = `curl -LO ${BASE}/${TARBALL}.tar.gz
curl -LO ${BASE}/${TARBALL}.tar.gz.sha256
sha256sum -c ${TARBALL}.tar.gz.sha256
tar xzf ${TARBALL}.tar.gz
cd ${TARBALL}
./install.sh --service
openvidia-rs setup`

const SOURCE = `git clone https://github.com/autcir/openvidia-harness.git
cd openvidia-harness
./install.sh              # build the release binary and install it
./install.sh --service    # also enable and restart the user service`

const CHECKS = `cd rust
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked --offline -- -D warnings
cargo test --workspace --locked --offline
node --test crates/ov-app/web/dashboard.test.cjs
node --test plugins/team/sidecars/team_board/test/`

const DASHBOARD: ReadonlyArray<readonly [string, string]> = [
  ['status', 'proxy state, port, active model, start, stop, restart'],
  ['stats', 'requests, success, rotations, cooldowns, rpm'],
  ['keys', 'nim per-key health, cooldown, rpm, add and remove'],
  ['providers', 'per-provider pools, endpoint health, catalogs, provider keys'],
  ['models', 'tested tools, recent, favorites, all, provider filter, search, checks'],
  ['bench', 'p95 ttft and tokens per second, from live traffic'],
  ['thinking', 'resolved for the active model, plus effort'],
  ['activity', 'live sse log stream'],
  ['cli setup', 'copy-paste snippets for the supported clients'],
]

const API: ReadonlyArray<readonly [string, string]> = [
  ['* /v1/{path}', 'forward to the prefixed provider, or nvidia nim for legacy ids'],
  ['POST /v1/responses', 'openai responses adapter'],
  ['POST /v1/messages', 'anthropic messages adapter'],
  ['GET /v1/models', 'merged nim and prefixed provider catalogs plus build metadata'],
  ['GET /health, /ready', 'health and key count'],
  ['GET /ops/traffic', 'per-model samples, reliability, ttft, tokens/s'],
  ['GET /api/status, /stats, /keys', 'dashboard state, token protected'],
  ['GET /api/providers', 'per-provider pools, keys, catalogs, token protected'],
  ['GET /ops/providers', 'per-provider ops summary, token protected'],
]

const CRATES: ReadonlyArray<readonly [string, string]> = [
  ['ov-app', 'http server, dashboard, cli, adapters, app state'],
  ['ov-config-core', 'config paths, key store, control token, atomic writes'],
  ['ov-http', 'upstream client, endpoint breaker, relay, provider fallback'],
  ['ov-rotation', 'key rotation, failure taxonomy, rpm ladders'],
  ['ov-protocol', 'sse, compaction, responses and messages translation'],
  ['ov-probe', 'validation probes and live catalog cycle'],
]

const EFFORT: ReadonlyArray<readonly [string, string]> = [
  ['moonshotai/kimi-k3.1-pro', 'native reasoning_effort: max'],
  ['z-ai/glm-5.3-flash', 'native reasoning_effort: low'],
  ['thinkingmachines/inkling-2-small', 'native reasoning_effort: none'],
  ['nvidia/*, poolside/*', 'thinking off, fast first token'],
  ['everything else', 'the model default'],
]

const ShotBar = ({ label }: { label: string }) => (
  <div className="shot-bar" aria-hidden="true">
    <span className="shot-url">{label}</span>
  </div>
)

export default function Page() {
  return (
    <>
      <Switchboard />

      <section className="band" id="features">
        <div className="wrap">
          <header className="band-head">
            <h2 className="h2">See which models work, before you use them.</h2>
            <p className="band-lead">
              The control page opens in your browser. It checks each key with a real request before
              saving it, and can test any model with the tools your coding agent needs.
            </p>
          </header>
          <figure className="shot">
            <img
              src="/shots/dashboard-top.webp"
              width={1280}
              height={860}
              alt="The OpenVidia dashboard: proxy running on port 1919, request counters and the model list with the NVIDIA catalog."
              loading="lazy"
            />
          </figure>

          <dl className="facts">
            <div>
              <dt>When a key hits its limit</dt>
              <dd>It cools down on its own and another key of the same provider takes the request.</dd>
            </div>
            <div>
              <dt>When a provider stops answering</dt>
              <dd>
                OpenVidia stops calling it for a while, then tries again. The number of attempts is
                limited, so your tool gets a reply and not an endless wait.
              </dd>
            </div>
            <div>
              <dt>When a model is slow</dt>
              <dd>
                Each model has its own time limit: 180 seconds for Kimi, 60 for MiniMax and GLM, 45
                for the NVIDIA models.
              </dd>
            </div>
            <div>
              <dt>When a model is down</dt>
              <dd>
                You choose. Automatic replacement is off until you turn it on, and every
                replacement is written in the reply.
              </dd>
            </div>
          </dl>
        </div>
      </section>

      <section className="band band-alt" id="start">
        <div className="wrap">
          <header className="band-head">
            <h2 className="h2">Install it with one command.</h2>
            <p className="band-lead">
              The installer writes <code>~/.local/bin/openvidia-rs</code> and the systemd user
              unit. It never uses root, and <code>setup</code> configures OpenCode and Jcode with
              backups.
            </p>
          </header>

          <div className="well well-solo">
            <div className="well-head">
              <span>one command, Linux x86_64</span>
              <CopyButton text={ONE_LINE} />
            </div>
            <pre>{ONE_LINE}</pre>
          </div>
          <p className="note">
            It downloads the latest release, checks its SHA-256 and runs the installer inside it.
            Add <code>| sh -s -- --service</code> to also enable the user service. The steps below do
            the same by hand.
          </p>

          <div className="split">
            <div className="well">
              <div className="well-head">
                <span>release tarball</span>
                <CopyButton text={INSTALL} />
              </div>
              <pre>{INSTALL}</pre>
            </div>
            <div className="well">
              <div className="well-head">
                <span>from source</span>
                <CopyButton text={SOURCE} />
              </div>
              <pre>{SOURCE}</pre>
            </div>
          </div>
          <p className="note">
            Rust 1.99 or newer for a source build. Python and Node are not required to run the
            proxy; Node is used only by the dashboard tests.
          </p>
          <p className="note">
            Windows gets the same proxy in{' '}
            <code>{`openvidia-rs-${RELEASE}-x86_64-pc-windows-gnu.zip`}</code>: extract it, run{' '}
            <code>install.ps1</code>, then <code>openvidia-rs setup</code>. No service manager, and
            configuration lives in <code>%APPDATA%\openvidia</code>.
          </p>
        </div>
      </section>

      <section className="band docs" id="docs">
        <div className="wrap">
          <header className="band-head docs-head">
            <h2 className="h2">How it works, and what to do when it doesn&rsquo;t.</h2>
            <p className="band-lead">
              A short reference for the behaviour that matters in daily use. The repository keeps
              the long form, the rollback details and the security policy.
            </p>
          </header>

          <div className="docs-grid">
            <DocRail />

            <div className="docs-body">
              <section id="how" className="sect">
                <h2 className="h">
                  <span className="num">01</span>
                  How it works
                </h2>
                <p>
                  Every request walks the same line: client, endpoint selection, key rotation,
                  model profiles and, for chat only, the optional provider fallback.
                </p>
                <FlowDiagram />
                <ul className="list">
                  <li>
                    A request that names a <code>provider/model</code> is never rewritten: only
                    the upstream <code>model</code> field loses the provider prefix.
                  </li>
                  <li>
                    The aliases <code>openvidia</code>, <code>claude-*</code>, <code>gpt-*</code>{' '}
                    and an empty model are classified locally from their text: extraction to the
                    small Nemotrons, code to Inkling, hard work to Step 5 with Kimi as the second
                    choice.
                  </li>
                  <li>
                    <code>x-openvidia-route</code> selects a route for one request,{' '}
                    <code>x-openvidia-agent</code> filters it by agent.
                  </li>
                  <li>
                    Inside a route, models with at least five recent samples are ordered by
                    reliability, then by median TTFT. Traffic reorders the candidates; it never
                    adds a model from outside the route.
                  </li>
                </ul>
                <p className="note">
                  The route file format is in <code>docs/rust/SMART-ROUTING.md</code>.
                </p>
              </section>

              <section id="rotation" className="sect">
                <h2 className="h">
                  <span className="num">02</span>
                  Rotation and timeouts
                </h2>
                <ul className="list">
                  <li>
                    The catch-all route probes the first attempt for 90 seconds, then applies the
                    model profile timeout.
                  </li>
                  <li>
                    Profiles: Kimi K3.1 at 180 seconds, MiniMax and z-ai at 60, the NVIDIA models
                    at 45, default 60. Responses and Messages reuse the profile of the first
                    attempt.
                  </li>
                  <li>
                    Gateway failures spend the bounded attempt budget. Worker exhaustion has its
                    own retry bound.
                  </li>
                  <li>
                    A queue deadline from NVIDIA answers <code>503</code> with{' '}
                    <code>Retry-After: 15</code>. A successful stream sends keepalive comments
                    until the first byte, where the protocol allows them.
                  </li>
                  <li>
                    Profiles live in <code>ov-app/src/model_profiles.rs</code>, the rotation engine
                    in <code>ov-rotation/src/engine.rs</code>.
                  </li>
                </ul>
              </section>

              <section id="thinking" className="sect">
                <h2 className="h">
                  <span className="num">03</span>
                  Thinking and effort
                </h2>
                <p>
                  One switch cannot fit every model, so the choice follows the model the proxy
                  actually serves. An explicit per-model entry wins, then the shipped policy, then
                  the global value.
                </p>
                <ul className="rows">
                  {EFFORT.map(([model, value]) => (
                    <li key={model}>
                      <code>{model}</code>
                      <span>{value}</span>
                    </li>
                  ))}
                </ul>
                <p className="note">
                  Inkling ignores the chat-template toggle, so the proxy turns its reasoning off
                  through the native level. The dashboard buttons write the per-model entry;{' '}
                  <code>auto</code> removes it and restores the policy.
                </p>
              </section>

              <section id="fallback" className="sect">
                <h2 className="h">
                  <span className="num">04</span>
                  Provider fallback
                </h2>
                <p>
                  Off by default, and deliberately narrow: a swap happens for chat only when the
                  requested model is queued, has an open circuit or fails every key rotation. A
                  model without a quality class is never swapped implicitly.
                </p>
                <ul className="list">
                  <li>
                    Swaps are announced in <code>X-OpenVidia-Served-Model</code>,{' '}
                    <code>X-OpenVidia-Failover</code>, the reply <code>model</code> field and{' '}
                    <code>failover.jsonl</code>.
                  </li>
                  <li>
                    <code>X-OpenVidia-Strict-Model: 1</code> disables swaps for one request.
                  </li>
                  <li>
                    With no allowed target the proxy answers <code>503</code>. It does not silently
                    answer with a weaker model.
                  </li>
                </ul>
                <p className="note">
                  Turn it on in the dashboard or with <code>fallback: auto</code> in{' '}
                  <code>model_options.json</code>.
                </p>
              </section>

              <section id="dashboard" className="sect">
                <h2 className="h">
                  <span className="num">05</span>
                  Dashboard
                </h2>
                <p>
                  <code>openvidia-rs</code> opens it in the system browser. There is no native
                  window and no tray in this build.
                </p>
                <figure className="shot shot-inline">
                  <ShotBar label="127.0.0.1:1919 · models" />
                  <img
                    src="/shots/dashboard-models.webp"
                    width={1264}
                    height={640}
                    alt="The models tab of the OpenVidia dashboard: filters, search and the list of models served by the proxy."
                    loading="lazy"
                  />
                </figure>
                <p className="shot-cap">
                  The models tab in the same real capture. The key panel stays closed.
                </p>
                <ul className="rows">
                  {DASHBOARD.map(([section, what]) => (
                    <li key={section}>
                      <span className="row-label">{section}</span>
                      <span>{what}</span>
                    </li>
                  ))}
                </ul>
                <p className="note">
                  The default <b>Tested tools</b> view requires fresh local evidence of streaming,
                  a forced tool call and a tool-result round trip. It is evidence, not a ranking: a
                  model can be listed by NVIDIA and still return 404 or time out.
                </p>
              </section>

              <section id="api" className="sect">
                <h2 className="h">
                  <span className="num">06</span>
                  API
                </h2>
                <ul className="rows">
                  {API.map(([route, what]) => (
                    <li key={route}>
                      <code>{route}</code>
                      <span>{what}</span>
                    </li>
                  ))}
                </ul>
                <p className="note">
                  <code>/v1/*</code> is unauthenticated, as in the Python version: any local
                  process that can reach the port can consume the quota. <code>/api/*</code> and{' '}
                  <code>/ops/*</code> require the control token.
                </p>
              </section>

              <section id="plugins" className="sect">
                <h2 className="h">
                  <span className="num">07</span>
                  Plugins
                </h2>
                <p>
                  <code>plugins/</code> holds the add-ons for the tools that use OpenVidia. The
                  first one is <b>Team for Antigravity</b>: swarm workers on the models that are
                  still alive, plus a side panel with Bench, Providers and Brain tabs.
                </p>
                <p>
                  The Bench tab reads the proxy&rsquo;s live traffic instead of the catalog. It
                  lists the models OpenVidia actually serves, with reliability, p95 TTFT and tokens
                  per second, over the last 20 samples once there are enough. It is the one place
                  in the project where the list is measured, not claimed.
                </p>
                <p className="note">
                  <a className="text-link" href={`${REPO}/tree/main/plugins`} target="_blank" rel="noreferrer">
                    Browse the plugins folder
                  </a>
                </p>
              </section>

              <section id="workspace" className="sect">
                <h2 className="h">
                  <span className="num">08</span>
                  Workspace
                </h2>
                <ul className="rows">
                  {CRATES.map(([crate, what]) => (
                    <li key={crate}>
                      <code>{crate}</code>
                      <span>{what}</span>
                    </li>
                  ))}
                </ul>
                <div className="well">
                  <div className="well-head">
                    <span>checks</span>
                    <CopyButton text={CHECKS} />
                  </div>
                  <pre>{CHECKS}</pre>
                </div>
                <p className="note">
                  Tests isolate user configuration and mock the upstream. Live provider checks need
                  real keys and spend quota, so they stay separate from the offline suite. No model
                  quality, tool support or availability is inferred from catalog metadata alone.
                </p>
              </section>

              <section id="rollback" className="sect">
                <h2 className="h">
                  <span className="num">09</span>
                  Rollback
                </h2>
                <p>
                  The last Python-capable tree is archived at the <code>python-final</code> tag and
                  on the <code>python</code> branch, both at <code>e36ec6d</code>. The Python
                  package reads and writes the same configuration files, so nothing is lost.
                </p>
                <ul className="list">
                  <li>
                    Stop the Rust unit, then check that nothing still holds the port:{' '}
                    <code>ss -ltnp &lsquo;sport = :1919&rsquo;</code>.
                  </li>
                  <li>Start the archived front end, or the Python already installed.</li>
                  <li>
                    Check <code>/health</code>, then send one real request through your client.
                    Never run both services at once.
                  </li>
                </ul>
                <p className="note">
                  <a
                    className="text-link"
                    href={`${REPO}/blob/main/docs/rust/ROLLBACK.md`}
                    target="_blank"
                    rel="noreferrer"
                  >
                    Read the rollback details
                  </a>
                </p>
              </section>

              <section id="security" className="sect">
                <h2 className="h">
                  <span className="num">10</span>
                  Security and license
                </h2>
                <div className="callout">
                  <p>
                    The proxy binds loopback only. Read{' '}
                    <a
                      className="text-link"
                      href={`${REPO}/blob/main/SECURITY.md`}
                      target="_blank"
                      rel="noreferrer"
                    >
                      SECURITY.md
                    </a>{' '}
                    before exposing it through a proxy, a tunnel or a shared host, and report
                    vulnerabilities privately, not in a public issue.
                  </p>
                  <p>
                    OpenVidia is MIT. Keys live in <code>~/.config/openvidia/</code>, in
                    cleartext: permissions reduce accidental exposure, they do not stop malicious
                    code running as the same user.
                  </p>
                </div>
              </section>
            </div>
          </div>
        </div>
      </section>

      <footer className="foot">
        <div className="wrap foot-in">
          <div className="foot-brand">
            <BrandInline />
            <p>One local address for every model.</p>
            <p className="foot-fine">MIT · Rust · keys stay on this machine.</p>
          </div>
          <nav className="foot-links" aria-label="Elsewhere">
            <a href={REPO} target="_blank" rel="noreferrer">
              Repository
            </a>
            <a href={`${REPO}/releases`} target="_blank" rel="noreferrer">
              Releases
            </a>
            <a href={`${REPO}/tree/main/plugins`} target="_blank" rel="noreferrer">
              Plugins
            </a>
            <a href={DOCS} target="_blank" rel="noreferrer">
              Documentation
            </a>
            <a href={`${REPO}/blob/main/SECURITY.md`} target="_blank" rel="noreferrer">
              Security
            </a>
            <a href={PRIVACY} target="_blank" rel="noreferrer">
              Privacy
            </a>
          </nav>
        </div>
        {/* Both strings are generated constants of this repository, never input. */}
        <div className="wrap foot-family" dangerouslySetInnerHTML={{ __html: familyFooter.en }} />
        <script type="application/ld+json" dangerouslySetInnerHTML={{ __html: familyJsonLd }} />
      </footer>
    </>
  )
}

function BrandInline() {
  return (
    <span className="brand foot-brand-word">
      <svg className="brand-mark" viewBox="0 0 32 32" role="img" aria-label="OpenVidia" focusable="false">
        <rect width="32" height="32" rx="8" fill="#0a0f0b" />
        <circle cx="16" cy="16" r="8.5" fill="none" stroke="#9bdc2e" strokeWidth="2" />
        <circle cx="16" cy="16" r="3.1" fill="#9bdc2e" />
      </svg>
      <span className="brand-word">OpenVidia</span>
    </span>
  )
}
