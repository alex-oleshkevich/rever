# GitHub API for reviewing pull requests

Checked 2026-12-28 against docs.github.com and the public GraphQL schemas. Nothing was tried with a token.

"Live" means an unauthenticated GET on a public repository, 2026-12-28. Nothing was tried with a token, and GraphQL refuses calls without one.

| Fact | Source |
|---|---|
| REST `https://api.github.com`, GHES `https://HOST/api/v3`; GraphQL `https://api.github.com/graphql`, GHES `https://HOST/api/graphql`; data residency `https://api.SUB.ghe.com` | [GHES REST](https://docs.github.com/en/enterprise-server@3.21/rest/meta/meta), [GraphQL](https://docs.github.com/en/enterprise-server@3.21/graphql/guides/forming-calls-with-graphql), [ghe.com](https://docs.github.com/en/enterprise-cloud@latest/admin/data-residency/feature-overview-for-github-enterprise-cloud-with-data-residency) |
| `X-GitHub-Api-Version: 2022-11-28` works on github.com and GHES 3.21; supported until 2028-03-10 | [versions](https://docs.github.com/en/rest/about-the-rest-api/api-versions) |
| `GET /meta` has `installed_version` on GHES only | [meta](https://docs.github.com/en/enterprise-server@3.21/rest/meta/meta) |
| `X-OAuth-Scopes` lists a classic token's scopes; `repo`, `public_repo` | [scopes](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/scopes-for-oauth-apps) |
| Primary limit: 403 **or** 429 with `x-ratelimit-remaining: 0`, wait until `x-ratelimit-reset` (epoch seconds). Secondary: 403 or 429, `retry-after` or at least a minute. GraphQL: **200** with an `errors` entry | [REST](https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api), [GraphQL](https://docs.github.com/en/graphql/overview/rate-limits-and-query-limits-for-the-graphql-api) |
| 5,000 requests and 5,000 points an hour; at most 80 requests a minute and 500 an hour that create content; a pause of 1 s between writes is recommended | same |
| SSO: 403 with `X-GitHub-SSO: required; url=…`, or 404; lists can be partial | [authenticating](https://docs.github.com/en/rest/authentication/authenticating-to-the-rest-api) |
| A resource your token can't see is a 404. A fine-grained token without the permission: "Resource not accessible by personal access token" | [troubleshooting](https://docs.github.com/en/rest/using-the-rest-api/troubleshooting-the-rest-api) |
| Fine-grained tokens can't contribute to public repositories of others, nor as an outside collaborator | [tokens](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens) |
| `If-None-Match` with a 304 costs nothing; not for unsafe methods, so not for GraphQL's POST | [best practices](https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api) |
| The PR's diff is three-dot: merge base to head | [comparing](https://docs.github.com/en/pull-requests/collaborating-with-pull-requests/proposing-changes-to-your-work-with-pull-requests/about-comparing-branches-in-pull-requests) |
| The web shows at most 300 files or 20,000 lines; REST lists at most 3,000 files. **Neither concerns rever: it diffs with git** | [limits](https://docs.github.com/en/repositories/creating-and-managing-repositories/repository-limits), [pulls](https://docs.github.com/en/rest/pulls/pulls) |
| compare lists files on its first page only, so `?per_page=1&page=2` answers `merge_base_commit` in 10 to 15 KB. Live: also for commits of a fork and for a PR with one commit | [compare](https://docs.github.com/en/rest/commits/commits#compare-two-commits) |
| Live: `base.sha` of 25 merged PRs was never the merge commit's parent, so it is older than the target's tip | none in the docs |
| Live: a renamed repository answers 301 with `Location: https://api.github.com/repositories/<id>/…` | [redirects](https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api) |
| `GET /repos/{o}/{r}/activity?ref=refs/heads/B` lists pushes and force pushes with `before`, `after`, `timestamp`. Live: also for a deleted branch and in a fork | [activity](https://docs.github.com/en/rest/repos/repos#list-repository-activities) |
| A SAML refusal in GraphQL: `type: FORBIDDEN`, `extensions.saml_failure: true` | seen by others: [cli/cli#11001](https://github.com/cli/cli/issues/11001) |
| The GraphQL types and fields rever uses are in the public schemas of github.com and GHES 3.19, 3.20, 3.21 | [schema](https://docs.github.com/en/graphql/overview/public-schema) |
| `gh auth token --hostname H` prints the token, refreshes one that expires, and shouldn't be killed early | [manual](https://cli.github.com/manual/gh_auth_token) |

## Errors, for every GitHub request

| Answer | Text |
|---|---|
| 401 | `{host} rejected the token: it is wrong, expired or revoked` (as today) |
| 429, or 403 with `retry-after`, or 403 with `x-ratelimit-remaining: 0`, or 403 whose `message` contains `secondary rate limit` | `{host} rate limit: try again in {N} s`. N is `retry-after`, else with remaining 0 `x-ratelimit-reset` minus now, else 60; from 1 to 3600 |
| 403 with `X-GitHub-SSO` that starts with `required` | `The token lacks a permission: authorize it for the organization's single sign-on on {host}` |
| 403 whose `message` starts with `Resource not accessible by` | the text names the permission that the call needs |
| another 403 | `{host} refused access (403): sign in there with a browser to see why` (as today) |
| 404 | not there, or the token can't see it |
| GraphQL `errors`, `type: RATE_LIMITED`, or any error with `x-ratelimit-remaining: 0` | the rate limit text |
| GraphQL `errors` with `extensions.saml_failure: true` | the single sign-on text |
| GraphQL `errors`, `type: INSUFFICIENT_SCOPES` | `The token lacks a permission: rever needs the scope repo` |
| GraphQL `errors`, `type: FORBIDDEN` | `The token lacks a permission: rever needs Pull requests: Read` |
| GraphQL `errors`, `type: NOT_FOUND` | the data is returned; the caller sees `repository: null` |
| other GraphQL `errors` | `{host} answered with an error: {message}`, cleaned with `display_lines` and cut to 200 characters |

The first match counts, in this order.


## Unverified

- Fine-grained tokens send no `X-OAuth-Scopes`.
- The names `RATE_LIMITED`, `INSUFFICIENT_SCOPES`, `NOT_FOUND` in GraphQL `errors[].type`: not in the docs. `FORBIDDEN` with `saml_failure` was seen in cli/cli#11001.
- Fetching a PR's head or an old push by commit from github.com and GHES.
- git's words for a refusal through single sign-on over https.
- `review-requested:@me` in GraphQL search with a fine-grained token.
- 422 for comment now and replies while a pending review exists; which commit a thread gets that is added to an older pending review; request changes without a summary.
- When GitHub moves `base.sha`, and how long it keeps activity and old commits.
- Anything on a real GHES or `*.ghe.com`.
