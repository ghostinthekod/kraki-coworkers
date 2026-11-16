# P8-02: Team members in `who_owns`

**Phase:** 8, Questions from the data · **Status:** doing · **Depends on:** P1-04
**References:** [kraki-questions.md](../research/kraki-questions.md) questions 6, 15; ADR 0001

## Goal

The usual follow-up to "who owns billing?" is "who on that team can review my PR?". `who_owns` names the team and its Mattermost channel, but not the people. Gitea knows them: every service team has its members (six each in the seed).

## Tasks

- [x] `who_owns` adds each owning team's members, up to 20 (a bigger team is only counted).
- [x] The members are read as the requester (`Sudo`), so Gitea's own visibility decides, as for every Gitea read. **Found while building:** Gitea shows a team's members only to that team's members, so most askers see none. `who_owns` therefore also lists the people recently active in the repository (commit and pull request authors), which anyone who can read the repository may see.
- [x] A team that doesn't exist (webhooks' `team-eng-webhooks`) still says `exists_in_gitea: false`, with no members.
- [x] The tool description mentions the members ("who to ask, who can review").

## Done when

- "Who on the billing team could review my PR?" names people: the members when the asker may see them, else those recently active in billing (Noa Moreau, Leila Petrov), and the team's channel.
- Eval case Q12 passes; B1–B4 still pass.
