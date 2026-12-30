# Development

## Changing the API

Routes are listed in `src/web/openapi/routes.rs`, which feeds both the router and [openapi.json](openapi.json). Each entry has the method, path, handler, a unique operation ID and a summary.

- Types in requests and responses derive `JsonSchema`; custom serde formats need their schema written out
- Path and query parameters are named structs
- What handlers don't return as a type, such as errors from middleware or a `404`, goes into `document_http` in `src/web/openapi/responses.rs`
- Doc comments on these types end up in the spec

After a change, run the tests and commit the result:

```sh
cargo test --locked --lib web::openapi
```

They fail when `docs/openapi.json` is out of date, and regenerate it. Don't edit it by hand. Bumping gerty's version changes it too.

They also send requests to every operation and check them against the spec. New operations need a successful request in `src/web/openapi/tests/scenarios.rs`, new response variants a case of their own.

CI runs the same tests and validates the document:

```sh
npx --yes @redocly/cli@2.99.0 lint --extends=spec docs/openapi.json
```
