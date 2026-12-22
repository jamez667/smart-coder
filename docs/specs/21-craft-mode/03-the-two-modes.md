## The two modes

```
┌──────────────────────────────────────────────────────────────┐
│                        sc-win                                 │
│                                                               │
│   ┌───────────────────────────────────────────────────────┐  │
│   │  CRAFT — always present                                │  │
│   │  editor · tabs · find/replace · undo · save            │  │
│   │  file tree · git · terminal · panel layout · settings  │  │
│   └───────────────────────────────────────────────────────┘  │
│                            +                                  │
│   ┌───────────────────────────────────────────────────────┐  │
│   │  ASSISTANT — additive, absent in Craft mode            │  │
│   │  chat · gates · proposals · line-comment fixes         │  │
│   │  swarm · plan flow · routing settings · health probe   │  │
│   │  remote mirror · compliance model summary              │  │
│   └───────────────────────────────────────────────────────┘  │
└──────────────────────────────────────────────────────────────┘
```

`Mode::Craft` and `Mode::Assistant`. One enum, persisted, consulted in exactly
two kinds of place: the view layer (what is rendered) and the model seam (what
may be constructed). Nowhere else.

