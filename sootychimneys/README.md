# Sooty Chimneys for Sunrise

Seven chimneys that smoke in the wind, get sooty while they work, and are scraped clean with an axe.

A port of [Sooty Chimneys](https://github.com/mortuusars/sootychimneys) 1.3.5 by mortuusars to [Sunrise](https://playsunrise.net) (Minecraft Java 26.3), written in Rust on Sunrise's mod API, under the original's licence (MIT, in `LICENSE`; see `NOTICE`).

## Differences from the original

- The optional JEI and Create integrations aren't part of this port.
- The wind's time of day comes from the synchronized clock through the sun's classic curve, because a client cannot read the sun-angle attribute (gap: sunrise-org/sunrise#5385).
