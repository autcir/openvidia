import { pathToFileURL } from 'node:url';
import { resolve as resolvePath, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const stub = pathToFileURL(resolvePath(here, 'stub', 'node_modules', 'sidecar_sdk', 'index.mjs')).href;

export async function resolve(specifier, context, nextResolve) {
  if (specifier === 'sidecar_sdk') {
    return { shortCircuit: true, url: stub };
  }
  return nextResolve(specifier, context);
}
