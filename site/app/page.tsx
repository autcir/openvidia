import { FlowScene } from '@/components/FlowScene'
import { ThemeToggle } from '@/components/ThemeToggle'
import { CopyButton } from '@/components/CopyButton'

const RELEASE = '3.0.1'
const TARBALL = `openvidia-rs-${RELEASE}-x86_64-unknown-linux-gnu`
const BASE = `https://github.com/autcir/openvidia/releases/download/v${RELEASE}`

const COMMANDS: ReadonlyArray<readonly [string, string]> = [
  ['openvidia-rs', 'start the proxy if needed and open the dashboard'],
  ['foreground', 'run the server in this terminal, or as the user unit'],
  ['serve', 'alias of foreground'],
  ['setup', 'configure opencode and jcode, with backups'],
  ['run <cli>', 'run one client against the proxy, no file edited'],
  ['--version', 'print the installed version'],
]

const DASHBOARD: ReadonlyArray<readonly [string, string]> = [
  ['status', 'proxy state, port, active model, start, stop, restart'],
  ['stats', 'requests, success, rotations, cooldowns, rpm'],
  ['keys', 'per-key health, cooldown, rpm, add and remove'],
  ['models', 'tested tools, recent, favorites, all, search, checks'],
  ['models', 'p95 ttft and tokens per second, from live traffic'],
  ['thinking', 'resolved for the active model, plus effort'],
  ['activity', 'live sse log stream'],
  ['cli setup', 'copy-paste snippets for the supported clients'],
]

const API: ReadonlyArray<readonly [string, string, string]> = [
  ['*', '/v1/{path}', 'forward to nvidia nim'],
  ['POST', '/v1/responses', 'openai responses adapter'],
  ['POST', '/v1/messages', 'anthropic messages adapter'],
  ['GET', '/v1/models', 'live api catalog plus build metadata'],
  ['GET', '/health, /ready', 'health and key count'],
  ['GET', '/ops/traffic', 'per-model samples, reliability, ttft, tokens/s'],
  ['GET', '/api/status, /stats, /keys', 'dashboard state, token protected'],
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

export default function Page() {
  return (
    <>
      <article id="intro" className="post">
        <p className="meta">≈ 4 minutes read · rust · mit</p>
        <h1>
          <span className="hatch">{RELEASE}</span> every free nvidia key
          <br />
          behind one local endpoint
        </h1>
        <ThemeToggle />
        <p className="lead">
          OpenVidia is a small local proxy that pools the free-tier keys of NVIDIA
          NIM. Your clients keep one URL, <code>localhost:1919/v1</code>, and the
          proxy picks the key, watches its rpm ladder, breaks the endpoint that
          fails and applies the timeout of the model that actually answers. It
          works with OpenCode, Codex CLI, Claude Code, the Antigravity desktop app
          and any OpenAI-compatible client.
        </p>
        <p className="lead">
          There is no python runtime and no pyo3 in the workspace: the last python
          tree is archived on the <code>python</code> branch and the{' '}
          <code>python-final</code> tag. One binary, one config directory, no
          daemon you have to reason about.
        </p>
      </article>

      <hr className="sep" />

      <figure className="scene-wrap">
        <FlowScene />
      </figure>

      <section id="install" className="sect">
        <h2 className="h">
          <span className="num">03</span> install
        </h2>
        <p>
          A tarball, its checksum and two commands. The installer writes{' '}
          <code>~/.local/bin/openvidia-rs</code> and the systemd user unit, and it
          never uses root.
        </p>
        <div className="well">
          <div className="well-head">
            <span>release tarball</span>
            <CopyButton
              text={`curl -LO ${BASE}/${TARBALL}.tar.gz
curl -LO ${BASE}/${TARBALL}.tar.gz.sha256
sha256sum -c ${TARBALL}.tar.gz.sha256
tar xzf ${TARBALL}.tar.gz
cd ${TARBALL}
./install.sh --service
openvidia-rs setup`}
            />
          </div>
          <pre>
            {`curl -LO ${BASE}/${TARBALL}.tar.gz
curl -LO ${BASE}/${TARBALL}.tar.gz.sha256
sha256sum -c ${TARBALL}.tar.gz.sha256
tar xzf ${TARBALL}.tar.gz
cd ${TARBALL}
./install.sh --service
openvidia-rs setup`}
          </pre>
        </div>
        <div className="well">
          <div className="well-head">
            <span>from source</span>
            <CopyButton
              text={`git clone https://github.com/autcir/openvidia.git
cd openvidia
./install.sh              # build the release binary and install it
./install.sh --service    # also enable and restart the user service`}
            />
          </div>
          <pre>
            {`git clone https://github.com/autcir/openvidia.git
cd openvidia
./install.sh              # build the release binary and install it
./install.sh --service    # also enable and restart the user service`}
          </pre>
        </div>
        <p className="note">
          rust 1.89 or newer for a source build. Python and node are not required
          to run the proxy; node is used only by the dashboard tests.
        </p>
      </section>

      <section id="plugins" className="sect">
        <h2 className="h">
          <span className="num">03</span> plugins
        </h2>
        <p>
          <code>plugins/</code> holds the add-ons for the tools that use
          OpenVidia. The first one is <b>Team for Antigravity</b>: swarm workers
          on the models that are still alive, plus a side panel with Bench,
          Providers and Brain tabs.
        </p>
        <p>
          The Bench tab reads the proxy live traffic instead of the catalog. It
          lists the models OpenVidia actually serves, with reliability, p95 TTFT
          and tokens per second, over the last 20 samples once there are enough.
          The link sits in the notice at the top of the page: it is the only
          place in the project where the list is measured, not claimed.
        </p>
        <p className="note">
          <a
            className="brk"
            href="https://github.com/autcir/openvidia/tree/main/plugins"
            target="_blank"
            rel="noreferrer"
          >
            plugins
          </a>
        </p>
      </section>

      <section id="commands" className="sect">
        <h2 className="h">
          <span className="num">06</span> commands
        </h2>
        <ul className="rows">
          {COMMANDS.map(([cmd, what]) => (
            <li key={cmd}>
              <code>{cmd}</code>
              <span>{what}</span>
            </li>
          ))}
        </ul>
        <p className="note">
          The dashboard URL carries a one-time token in the query string. The page
          moves it into <code>sessionStorage</code> and strips it from the visible
          URL. <code>update</code> is not part of the binary: replace the tarball
          and restart the user service.
        </p>
      </section>

      <section id="how" className="sect">
        <h2 className="h">
          <span className="num">05</span> how it works
        </h2>
        <p>
          Every request walks the same line: client, endpoint selection, key
          rotation, model profiles and, for chat only, the optional provider
          fallback. Output already sent to the client is never replayed.
        </p>
        <div className="well">
          <div className="well-head">
            <span>one endpoint, four routes</span>
            <CopyButton
              text={`Client -> localhost:1919/v1 -> OpenVidia -> NVIDIA NIM
                              |-- chat/completions: OpenCode, OpenAI clients
                              |-- responses: Codex adapter
                              |-- messages: Claude Code adapter
                              \`-- models: live API catalog plus Build metadata`}
            />
          </div>
          <pre>
            {`Client -> localhost:1919/v1 -> OpenVidia -> NVIDIA NIM
                              |-- chat/completions: OpenCode, OpenAI clients
                              |-- responses: Codex adapter
                              |-- messages: Claude Code adapter
                              \`-- models: live API catalog plus Build metadata`}
          </pre>
        </div>
        <ul className="list">
          <li>
            A request that names a <code>provider/model</code> is never rewritten.
          </li>
          <li>
            The aliases <code>openvidia</code>, <code>claude-*</code>,{' '}
            <code>gpt-*</code> and an empty model are classified locally from
            their text: extraction to the small Nemotrons, code to Inkling, hard
            work to Step 5 with Kimi as the second choice.
          </li>
          <li>
            <code>x-openvidia-route</code> selects a route for one request,{' '}
            <code>x-openvidia-agent</code> filters it by agent.
          </li>
          <li>
            Inside a route, models with at least five recent samples are ordered
            by reliability, then by median TTFT. Traffic reorders the candidates;
            it never adds a model from outside the route.
          </li>
        </ul>
        <p className="note">docs/rust/SMART-ROUTING.md has the route file format.</p>
      </section>

      <section id="rotation" className="sect">
        <h2 className="h">
          <span className="num">05</span> rotation and timeouts
        </h2>
        <ul className="list">
          <li>
            The catch-all route probes the first attempt for 90 seconds, then
            applies the model profile timeout.
          </li>
          <li>
            Profiles: Kimi K3.1 at 180 seconds, MiniMax and z-ai at 60, the NVIDIA
            models at 45, default 60. Responses and Messages reuse the profile of
            the first attempt.
          </li>
          <li>
            Gateway failures spend the bounded attempt budget. Worker exhaustion
            has its own retry bound.
          </li>
          <li>
            A queue deadline from NVIDIA answers <code>503</code> with{' '}
            <code>Retry-After: 15</code>. A successful stream sends keepalive
            comments until the first byte, where the protocol allows them.
          </li>
          <li>
            Profiles live in <code>ov-app/src/model_profiles.rs</code>, the
            rotation engine in <code>ov-rotation/src/engine.rs</code>.
          </li>
        </ul>
      </section>

      <section id="thinking" className="sect">
        <h2 className="h">
          <span className="num">04</span> thinking and effort
        </h2>
        <p>
          One switch cannot fit every model, so the choice follows the model the
          proxy actually serves. An explicit per-model entry wins, then the
          shipped policy, then the global value.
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
          Inkling ignores the chat-template toggle, so the proxy turns its
          reasoning off through the native level. The dashboard buttons write the
          per-model entry; <code>auto</code> removes it and restores the policy.
        </p>
      </section>

      <section id="fallback" className="sect">
        <h2 className="h">
          <span className="num">04</span> fallback
        </h2>
        <p>
          Off by default, and deliberately narrow: a swap happens for chat only
          when the requested model is queued, has an open circuit or fails every
          key rotation. A model without a quality class is never swapped
          implicitly.
        </p>
        <ul className="list">
          <li>
            Swaps are announced in <code>X-OpenVidia-Served-Model</code>,{' '}
            <code>X-OpenVidia-Failover</code>, the reply <code>model</code> field
            and <code>failover.jsonl</code>.
          </li>
          <li>
            <code>X-OpenVidia-Strict-Model: 1</code> disables swaps for one
            request.
          </li>
          <li>
            With no allowed target the proxy answers <code>503</code>. It does not
            silently answer with a weaker model.
          </li>
        </ul>
        <p className="note">
          Turn it on in the dashboard or with <code>fallback: auto</code> in{' '}
          <code>model_options.json</code>.
        </p>
      </section>

      <section id="dashboard" className="sect">
        <h2 className="h">
          <span className="num">06</span> dashboard
        </h2>
        <p>
          <code>openvidia-rs</code> opens it in the system browser. There is no
          native window and no tray in this build.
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
          The default <b>Tested tools</b> view requires fresh local evidence of
          streaming, a forced tool call and a tool-result round trip. It is
          evidence, not a ranking: a model can be listed by NVIDIA and still
          return 404 or time out.
        </p>
      </section>

      <section id="api" className="sect">
        <h2 className="h">
          <span className="num">04</span> api
        </h2>
        <ul className="rows">
          {API.map(([method, path, what]) => (
            <li key={path}>
              <code>{method}</code>
              <code>{path}</code>
              <span>{what}</span>
            </li>
          ))}
        </ul>
        <p className="note">
          <code>/v1/*</code> is unauthenticated, as in the Python version: any
          local process that can reach the port can consume the quota.{' '}
          <code>/api/*</code> and <code>/ops/*</code> require the control token.
        </p>
      </section>

      <section id="workspace" className="sect">
        <h2 className="h">
          <span className="num">05</span> workspace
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
            <CopyButton
              text={`cd rust
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked --offline -- -D warnings
cargo test --workspace --locked --offline
node --test crates/ov-app/web/dashboard.test.cjs
node --test plugins/team/sidecars/team_board/test/`}
            />
          </div>
          <pre>
            {`cd rust
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked --offline -- -D warnings
cargo test --workspace --locked --offline
node --test crates/ov-app/web/dashboard.test.cjs
node --test plugins/team/sidecars/team_board/test/`}
          </pre>
        </div>
        <p className="note">
          Tests isolate user configuration and mock the upstream. Live provider
          checks need real keys and spend quota, so they stay separate from the
          offline suite. No model quality, tool support or availability is
          inferred from catalog metadata alone.
        </p>
      </section>

      <section id="rollback" className="sect">
        <h2 className="h">
          <span className="num">03</span> rollback
        </h2>
        <p>
          The last Python-capable tree is archived at the{' '}
          <code>python-final</code> tag and on the <code>python</code> branch,
          both at <code>e36ec6d</code>. The Python package reads and writes the
          same configuration files, so nothing is lost.
        </p>
        <ul className="list">
          <li>
            Stop the Rust unit, then check that nothing still holds the port:{' '}
            <code>ss -ltnp &lsquo;sport = :1919&rsquo;</code>.
          </li>
          <li>Start the archived front end, or the Python already installed.</li>
          <li>
            Check <code>/health</code>, then send one real request through your
            client. Never run both services at once.
          </li>
        </ul>
        <p className="note">
          Details and file formats in{' '}
          <a
            className="brk"
            href="https://github.com/autcir/openvidia/blob/main/docs/rust/ROLLBACK.md"
            target="_blank"
            rel="noreferrer"
          >
            docs/rust/ROLLBACK.md
          </a>
          .
        </p>
      </section>

      <section id="security" className="sect">
        <h2 className="h">
          <span className="num">02</span> security and license
        </h2>
        <p>
          The proxy binds loopback only. Read{' '}
          <a
            className="brk"
            href="https://github.com/autcir/openvidia/blob/main/SECURITY.md"
            target="_blank"
            rel="noreferrer"
          >
            SECURITY.md
          </a>{' '}
          before exposing it through a proxy, a tunnel or a shared host, and
          report vulnerabilities privately, not in a public issue.
        </p>
        <p className="note">
          OpenVidia is MIT. Keys live in <code>~/.config/openvidia/</code>, in
          cleartext: permissions reduce accidental exposure, they do not stop
          malicious code running as the same user.
        </p>
      </section>

      <footer className="foot">
        <div className="foot-links">
          <a className="brk" href="https://github.com/autcir/openvidia" target="_blank" rel="noreferrer">
            repository
          </a>
          <a
            className="brk"
            href="https://github.com/autcir/openvidia/releases"
            target="_blank"
            rel="noreferrer"
          >
            releases
          </a>
          <a
            className="brk"
            href="https://github.com/autcir/openvidia/tree/main/plugins"
            target="_blank"
            rel="noreferrer"
          >
            plugins
          </a>
          <a
            className="brk"
            href="https://github.com/autcir/openvidia/blob/main/docs"
            target="_blank"
            rel="noreferrer"
          >
            docs
          </a>
        </div>
        <p className="by">built in rust, run locally, quota pooled from free keys.</p>
      </footer>
    </>
  )
}