import Person, { type Named } from "./user";

export class Admin extends Person implements Named {
  scores: Map<string, number> = new Map();

  max(): number {
    super.rename("x");
    this.rename("y");
    this.scores.get("z");
    return Math.max(1, 2);
  }

  get(id: string): string {
    return id;
  }
}

export const boss = new Admin("b");
boss.rename("c");
boss.max();
const table: Record<string, string> = { save: "a" };
context.save();
