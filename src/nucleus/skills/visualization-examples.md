# Visualization examples

```viz
bar
-3 Net loss
42 North region
```

```viz
pie
70 Completed work
30 Remaining work
```

```viz
table
|Task name|Status|
|Build \| test|Ready|
|Path|a\\b|
```

```viz
line
|Day|Requests|Errors|
|Mon|20|2|
|Tue|35|1|
```

```viz
graph
web: Web app
db: Database
web -> db: Query
```

```viz
sequence
u: User
s: Server
u -> s: Request
s -> u: Response
```

```viz
ui
size 320 180
rect 10 10 300 160 surface
text 20 20 Settings panel
rect 20 60 120 30 accent
text 30 65 Save changes
line 20 105 300 105
circle 40 130 8
arrow 60 130 100 130
```

Mixed report: the build passed. Preview and recording:

```viz
bar
12 Passed checks
0 Failed checks
```

```viz
image
assets/build preview.png
Build preview
```

```viz
video
/tmp/build demo.mp4
Demo recording
```
