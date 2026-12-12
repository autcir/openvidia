type RepoResponse = {
  stargazers_count?: number
}

/**
 * Star count read at build time only. The site stays static, so a failed
 * request simply omits the number instead of failing the build.
 */
export async function repoStars(): Promise<number | null> {
  try {
    const response = await fetch('https://api.github.com/repos/autcir/openvidia', {
      headers: { accept: 'application/vnd.github+json' },
    })
    if (!response.ok) return null
    const data = (await response.json()) as RepoResponse
    return typeof data.stargazers_count === 'number' ? data.stargazers_count : null
  } catch {
    return null
  }
}

export function formatStars(count: number): string {
  if (count < 1000) return String(count)
  return `${(count / 1000).toFixed(1).replace(/\.0$/, '')}k`
}