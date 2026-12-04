import {DetailBaker,initSync} from './pkg/dual/twinview.js';
import {runBaker} from './bake-thread.mjs';
runBaker(initSync,DetailBaker);
