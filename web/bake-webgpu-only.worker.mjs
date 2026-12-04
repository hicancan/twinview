import {DetailBaker,initSync} from './pkg/webgpu-only/twinview.js';
import {runBaker} from './bake-thread.mjs';
runBaker(initSync,DetailBaker);
