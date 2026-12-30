<?php

namespace App\Models;

class User extends Model
{
    public const ROLE = 'guest';

    public function __construct(private string $name) {}

    public function label(): string
    {
        return $this->name . $this->suffix() . self::ROLE;
    }

    public function store(): void
    {
        parent::save();
        $this->save();
        $this->stamp();
        throw new \Exception('x');
    }

    private function suffix(): string { return ''; }
}
