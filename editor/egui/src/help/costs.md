# What the options cost

Every Song settings entry with a cost, against its first choice: **Bytes** the exported `.sid` grows
by, **Cycles** the player spends more a frame, rounded. A choice with nothing in the song to act on
costs nothing. The Export page's [packing scheme](export.md#packing-scheme) has costs of its own.

## Song

| Setting | Choice | Bytes | Cycles |
|---|---|---|---|
| [Calls a frame](settings.md#calls-a-frame) | 1 | - | - |
|  | 2 | +13 | about x2 |
|  | 4 | +13 | about x4 |
| [Voice rates](settings.md#voice-rates) | 1x on every voice | - | - |
|  | faster on any voice | about +150 | each extra call: 2/3 to all of the cycles at 1x |
| [Swing](settings.md#swing) | none | - | - |
|  | any swing | +18 | +19 a tick |
| [Last clip wins](settings.md#last-clip-wins) | off | - | - |
|  | on | 0 to about 60 | - |

## Hard restart

| Setting | Choice | Bytes | Cycles |
|---|---|---|---|
| [Hard restart (HR)](settings.md#hard-restart-hr) | Off | - | - |
|  | On | +11 to +44 | - |
| [HR window](settings.md#hr-window) | Stopped | - | - |
|  | Running | about -20 | about +10 |
|  | Pulse held | -17 to +5 | about the same |
| [SID write order](settings.md#sid-write-order) | Delay-bug safe | - | - |
|  | Envelope first | +25 to +80 | about the same |
|  | Gate first | -8 | a few fewer a frame |

## Player options

| Setting | Choice | Bytes | Cycles |
|---|---|---|---|
| [Origin](settings.md#origin) | SIDbase | - | - |
|  | GoatTracker | about -15 | about -4 |
|  | CensorEd | about +40 | about +55 |
|  | SidFactory2 | about +130 | about +35 |
|  | SID-Wizard | about +50 | about +15 |
| [Filter rule](settings.md#filter-rule) | The owner voice seizes it | - | - |
|  | Any voice seizes it | about -4 | - |
|  | Any voice, routing per program | about -4 to +40 | - |
| [Cutoff seed](settings.md#cutoff-seed) | Publish the head | - | - |
|  | Fold the seed into the first step | about -10 | about -2 |
|  | Hold (nothing on the seize frame) | about +5 | about +2 |
|  | No head at all | about -10 | about -2 |
| [Cutoff curves](settings.md#cutoff-curves) | 8 bits | - | - |
|  | 11 bits | about +20 | about +19 |
| [Cutoff Offset](settings.md#cutoff-offset) | Off | - | - |
|  | On | about +20 | about +1 |
| [Glide rule](settings.md#glide-rule) | Chain | - | - |
|  | Fused | -140 to +700 | - |
| [Bend lines](settings.md#bend-lines) | Frequency | - | - |
|  | Pitch | about +100 to +220 | -20 to -40 a line |
| [Layered pitch](settings.md#layered-pitch) | Off | - | - |
|  | On | -190 to +20 | +20 to +155 |
| [Vibrato centring](settings.md#vibrato-centring) | Off | - | - |
|  | On | +19 | - |
| [Arpeggio lane](settings.md#arpeggio-lane) | Off | - | - |
|  | On | +110 to +440 | +35 to +155 |
| [1st Frame Arp](settings.md#1st-frame-arp) | As long as the rest | - | - |
|  | A frame shorter | -3 | - |
| [Sticky ARP](settings.md#sticky-arp) | Off | - | - |
|  | On | +26 | +9 a note start |
| [Buffered writes](settings.md#buffered-writes) | Off | - | - |
|  | On, Full | +11 | about +350 |
|  | On, Per voice | +73 | about +230 |
| [Buffer](settings.md#buffer) | Full | +11 | about +350 |
|  | Per voice | +73 | about +230 |
| [Quantize](settings.md#quantize) | On, or no note delay in the song | - | - |
|  | Off, with note delays in the song | about +230, and 2 a note delay | about +3 to +13 |
