import { add, total as sum } from "./lib/math";
import { helper } from "#lib/helper";
import User from "@/models/user";
import * as math from "./lib/math";
import { fromBarrel, renamed } from "./lib";
import { tiny } from "tiny";
import { typed, unlisted } from "typed";
import { scoped } from "@scope/pkg";
const legacy = require("./legacy");

const limit = 10;

export function run(limit: number) {
  const user = new User("a");
  user.rename("b");
  math.add(1, limit);
  legacy.start();
  {
    const limit = "inner";
    console.log(limit);
  }
  return add(limit, sum([1]));
}

const later = (value: string) => value.length + limit;
fromBarrel(renamed, helper, tiny, typed, unlisted, scoped);
sharedThing();
document.queryAnything();
type Box<T> = { content: T };
