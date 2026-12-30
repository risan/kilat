export interface Named {
  name: string;
}

export default class User implements Named {
  constructor(public name: string) {}

  rename(name: string): void {
    this.name = name;
    this.touch();
  }

  private touch() {}
}
