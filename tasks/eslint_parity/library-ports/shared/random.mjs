/** A random source that gives the same inputs again for the same seed, for `library-ports.mjs`. */
export function makeRandom(seed) {
  let state = seed;
  /** Mulberry32. */
  const random = () => {
    state = (state + 0x6d2b79f5) | 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
  const below = (limit) => Math.floor(random() * limit);
  return {
    below,
    pick: (list) => list[below(list.length)],
    chance: (percent) => random() * 100 < percent,
    /** Up to `limit` results of `make`, at least `least`. */
    some: (limit, make, least = 0) => Array.from({ length: least + below(limit - least + 1) }, make),
  };
}
