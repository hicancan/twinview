import {geoScenePoint} from './camera.mjs';

const LIMIT = 4096;
const SLOTS = 2;
const MAX_PENDING = LIMIT * SLOTS;

export function labelVisibility(viewer, origin) {
  let pending = [], queued = 0, scheduled = false, dead = false;
  const inFlight = new Map();

  // One typed-array transfer, one tiny GPU render/copy and a batched result.
  // Synchronous consumers share a transaction, but keep independent promises.
  function flush() {
    scheduled = false;
    while (!dead && pending.length && inFlight.size < SLOTS) {
      const requests = [];
      let count = 0;
      while (pending.length && count + pending[0].count <= LIMIT) {
        const request = pending.shift();
        count += request.count;
        requests.push(request);
      }
      queued -= count;
      const coordinates = requests.length === 1 ? requests[0].coordinates : new Float32Array(count * 3);
      if (requests.length > 1) {
        let offset = 0;
        for (const request of requests) {
          coordinates.set(request.coordinates, offset);
          offset += request.coordinates.length;
        }
      }
      try {
        inFlight.set(viewer.begin_visibility(coordinates), requests);
      } catch (e) {
        for (const request of requests) request.reject(e);
      }
    }
  }

  return {
    async visible(points) {
      if (dead) throw Error('Renderer is disposed');
      if (!Array.isArray(points)) throw new TypeError('expected an array of coordinates');
      const count = points.length;
      if (count === 0) return [];
      if (count > LIMIT) throw new RangeError(`visibility is limited to ${LIMIT} points per batch`);
      if (queued + count > MAX_PENDING) throw new RangeError('too many waiting visibility points');
      const coordinates = new Float32Array(count * 3);
      for (let i = 0; i < count; i++) coordinates.set(geoScenePoint(points[i], origin), i * 3);
      return new Promise((resolve, reject) => {
        pending.push({coordinates, count, resolve, reject});
        queued += count;
        if (!scheduled) {
          scheduled = true;
          queueMicrotask(flush);
        }
      });
    },
    tick() {
      for (const [slot, requests] of inFlight) {
        try {
          const bytes = viewer.poll_visibility(slot);
          if (bytes == null) continue;
          inFlight.delete(slot);
          let cursor = 0;
          for (const request of requests) {
            request.resolve(Array.from(bytes.subarray(cursor, cursor + request.count), Boolean));
            cursor += request.count;
          }
        } catch (e) {
          inFlight.delete(slot);
          for (const request of requests) request.reject(e);
        }
      }
      if (!scheduled && pending.length) {
        scheduled = true;
        queueMicrotask(flush);
      }
    },
    dispose() {
      dead = true;
      const error = Error('Renderer is disposed');
      for (const request of pending) request.reject(error);
      for (const requests of inFlight.values()) for (const request of requests) request.reject(error);
      pending = [];
      queued = 0;
      inFlight.clear();
    },
  };
}
