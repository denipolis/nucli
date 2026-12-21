# Monthly performance report

## Net balances

```viz
line
|Month|North|South|
|Jan|-12|4|
|Feb|0|-2|
|Mar|7|9|
```

Both regions finished March with positive balances.

## Lead distribution

```viz
pie
2 New leads
3 In review
5 Won
```

## Feature ownership

```viz
table
|Feature|Owner|
|A \| B|Owner A|
|Search||
```

## Illustrative assets

```viz
image
results/Sign in.png
Sign-in screen
```

```viz
video
results/Walk through.mp4
Product walkthrough
```

## Web request and job queue

```viz
graph
web: Web app
api: API
queue: Job queue
web -> api: Request
api -> queue: Enqueue
queue -> api: Retry
api -> web: Response
```

## Upload sequence

```viz
sequence
client: Client
storage: Storage
observer: Observer
client -> storage: Upload
storage -> client: Acknowledge
client -> observer: Notify
```

## Account settings

```viz
ui
size 340 226
rect 10 10 320 206 surface
text 24 24 Account settings
text 24 58 Email address
rect 24 80 292 34 border
text 35 89 Email placeholder
rect 24 132 18 18 border
text 52 132 Weekly summaries
line 24 168 316 168
rect 140 180 82 26 border
text 158 184 Cancel
rect 232 180 84 26 accent
text 257 184 Save
```

## Annotated shape

```viz
ui
size 320 180
rect 16 16 288 148 border
circle 104 90 38
arrow 190 90 146 90
text 194 82 Circle
```

## Quarterly changes

```viz
bar
-4 Q1
3 Q2
0 Q3
12 Q4
```

# Monthly overview

### Net balances

```viz
line
|Month|North|South|
|Jan|-12|4|
|Feb|0|-2|
|Mar|7|9|
```

### Lead pipeline

```viz
pie
2 New leads
3 In review
5 Won
```

### Feature ownership

```viz
table
|Feature|Owner|
|A \| B|Owner A|
|Search||
```

### Product previews

```viz
image
results/Sign in.png
Illustrative sign-in screen
```

```viz
video
results/Walk through.mp4
Illustrative product walkthrough
```

### Application flow

```viz
graph
web: Web app
api: API
queue: Job queue
web -> api: Request
api -> queue: Enqueue
queue -> api: Retry
api -> web: Response
```

### Upload sequence

```viz
sequence
client: Client
storage: Storage
observer: Observer
client -> storage: Upload
storage -> client: Acknowledge
client -> observer: Notify
```

### Account settings

```viz
ui
size 360 224
rect 4 4 352 216 surface
text 20 30 Account settings
text 20 65 Email address
rect 20 75 320 34 border
text 32 97 Email placeholder
rect 20 128 16 16 border
text 46 141 Weekly summaries
rect 164 170 82 32 border
text 182 190 Cancel
rect 256 170 84 32 accent
text 282 190 Save
```

### Annotated drawing

```viz
ui
size 360 180
rect 16 16 210 148 border
circle 121 90 44
arrow 278 90 169 90
text 246 72 Circle
```

### Quarterly changes

```viz
bar
-4 Q1
3 Q2
0 Q3
12 Q4
```

# Release report

## Response time

Build 3 is 20.8% faster than Build 1.

```viz
line
|Build|Response time (ms)|
|Build 1|120|
|Build 2|80|
|Build 3|95|
```

## Check results

90% pass rate across 10 checks.

```viz
pie
9 Passing
1 Failed
```

## Request flow

```viz
sequence
browser: Browser
api: API
db: DB
browser -> api: Request
api -> db: Query
db -> api: Result
api -> browser: Response
```

## Publish confirmation

```viz
ui
size 320 144
rect 4 4 312 136 surface
text 20 24 Publish release?
line 20 60 300 60
rect 124 86 76 34 border
text 145 94 Back
rect 210 86 90 34 accent
text 231 94 Publish
```

## Screenshot

```viz
image
/tmp/example-media/mixed report.png
Release screenshot
```

## Demo

```viz
video
/tmp/example-media/clip with spaces.mp4
Release walkthrough
```
