<?php

namespace App\Models;

abstract class Model
{
    public function save(): bool { return true; }
}
