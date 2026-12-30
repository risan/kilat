#!/usr/bin/env node
import React, { useState, type FC } from 'react';
import type { User } from "./types";

/**
 * Shows a user.
 * @param {string} name - the name
 * @returns {JSX.Element}
 */
export const Card: FC<Props> = ({ name, age = 3, ...rest }: Props) => {
  const [open, setOpen] = useState<boolean>(false);
  const ratio = age / 2 / MAX_AGE;
  const re = /[a-z/]+\/(\d+)/gi.test(name) ? /x/ : null;
  const text = `Hi ${name.toUpperCase()} and ${open ? `yes ${{ a: 1 }.a}` : 'no\n'}!`;

  return (
    <>
      {/* a comment */}
      <div className="card" onClick={() => setOpen(!open)} {...rest}>
        Hello, {name}! It's a &quot;test&quot;
        {open && <Foo.Bar id={1} render={(x) => <b>{x}</b>} />}
        <input disabled value='a' />
      </div>
    </>
  );
};

@Component({ selector: 'app' })
abstract class Store<T extends object = {}> extends Base implements Iface {
  private readonly items: Map<string, T[]> = new Map();
  static #count = 0;
  name?: string;

  constructor(public id: number) {
    super();
    this.items = id as unknown as any;
  }

  get size(): number {
    return this.items.size;
  }

  async delete(key: string): Promise<void> {
    if (key in this.items) {
      await this.items.delete(key);
    }

    for (const item of this.items) {
      console.log(item, typeof item === 'object', 0xff, 1_000n, 1.5e-3);
    }
  }

  handler = async (event: Event) => {
    this.#count++;
  };
}

interface Props {
  name: string;
  onChange?: (value: string) => void;
}

type Id = string | number;
enum Color { Red, GREEN = 'green' }

function isUser(value: unknown): value is User {
  return !!value && typeof value === 'object';
}

export default Card;
const type = 1;
const from = type + 2;
