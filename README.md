# Foo Corp internal systems

A local copy of Foo Corp's internal tools, pre-filled with people, teams and history.

The Kraki coworker platform in [solution/](solution/README.md) runs on top of it.

| System | URL | Admin login |
|---|---|---|
| Mattermost (chat) | http://localhost:8065 | `admin` / `Foo-Admin-2026!` |
| Gitea (code) | http://localhost:3000 | `foo-admin` / `Foo-Admin-2026!` |
| BookStack (wiki) | http://localhost:6875 | `admin@foo.example` / `Foo-Admin-2026!` |
| Redmine (tickets) | http://localhost:3080 | `admin` / `Foo-Admin-2026!` |

Every employee has an account, e.g. `lee.kowalski` / `Foo-User-2026!` (BookStack uses the email, `lee.kowalski@foo.example`).

## Start

Needs Docker with Compose and about 2 GB of free memory.

```sh
docker compose -p kraki up -d --wait
```

The first start restores everything from `seed/` (under a minute).

## Reset

```sh
docker compose -p kraki down -v
```

## The coworker platform

Everything for the coworker platform is in [solution/](solution/README.md): the coworker platform
(Rust services, evals, docs, the Kraki app). Start it with `cargo xtask up` from `solution/`;
it brings up this stack too. The files at the root are the Foo Corp stack.
