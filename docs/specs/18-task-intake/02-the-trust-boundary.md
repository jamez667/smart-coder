## The trust boundary

The daemon **dials out**. It is not a server, and nothing reaches it.

```
   phone / browser
        │
        │  HTTPS
        ▼
 ┌────────────────────────────────────────┐
 │  hosted web server                     │  intake · status · review
 │  queue of requests + drafted specs     │  no workspace · no model · no FS
 └────────────────────────────────────────┘
        ▲                     │
        │  long-poll: any     │  push: the drafted spec
        │  work for me?       ▼
 ┌──────────────────────────────────────────────┐
 │  sc-daemon — the developer's own machine     │
 │  repos · model backend · filesystem          │   ([19](19-queue-and-runner.md))
 └──────────────────────────────────────────────┘
```

Everything above is untrusted input. Everything below is the existing local
product. **The daemon has no listening socket**: it opens outbound HTTPS to the
server, asks whether there is work, drafts locally, and pushes the result back.

This inverts an earlier design in which the surface bound loopback and exposure
was delegated to `tailscale serve`, and the inversion is a strict improvement.
That design leaned on two things the code did not actually provide:
the mirror server bound **whatever address its caller passed**, so loopback was
a convention of the desktop's call site rather than a property (it is a property
now: `start_mirror` binds `127.0.0.1` itself
<!--@ crates/sc-web/src/mirror_server.rs -->); and a loopback surface **cannot
distinguish `tailscale serve` from `tailscale funnel`**, the latter publishing to
the open internet with both arriving as loopback traffic. A funnelled surface
with an approve route was the worst case that design admitted.

Dialling out removes the class rather than guarding it. There is no bind address
to get wrong, no tunnel to misconfigure, and no local surface that could be
published by accident — because the surface is *meant* to be public and the
daemon is unreachable by construction. It also works from a coffee shop or behind
corporate NAT, needing no inbound firewall hole and no stable address.

> **Tailscale belongs to the Android agent connection only.** That is the phone
> attaching to a *live desktop session* — the remote mirror, served from the agent
> plugin <!--@ crates/sc-plugin-agent/src/remote.rs -->, which dies with the editor
> because the host kills its plugins. It is not
> part of this surface, the daemon, or the hosted API, none of which should grow a
> `tailscale serve` hint, a funnel guard, or a MagicDNS lookup.

The mirror is still worth contrasting, because the two are easily conflated:

| | Remote mirror (built) | This surface |
| --- | --- | --- |
| Attaches to | A live agent-plugin session | A hosted queue |
| Reached over | Tailscale, phone → PC | Ordinary HTTPS to a server |
| Direction | Phone dials the PC | The PC dials the server |
| Survives the GUI closing | No | Yes |
| Can *start* work | Only on an approve — a message is classified first, and a change request arrives as a card | Yes — files a request |
| Owner of the run | The desktop process | `sc-daemon` ([19](19-queue-and-runner.md)) |

