<?php

namespace App\Http;

use Acme\Tools\Hammer as Tool;
use App\Models\{Model, User};
use Old_Thing;

class UserController
{
    public function show(User $user, int $id)
    {
        $tool = new Tool();
        $tool->strike();
        $label = $user->label();
        $user->save();
        $role = User::ROLE;
        $other = new \App\Models\User("Hi {$label}");
        new Old_Thing();
        return array_map(fn ($item) => $item . $label, [$id, $role]);
    }
}

function show_all() {
    $label = 'x';
    require __DIR__ . '/../helpers.php';
    return app_helper($label);
}
